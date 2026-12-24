// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_kern_core::address::{PAGE_SIZE, ProcessAddress};
use ams_kern_core::memory::{Attribute, DisableMerge, Permission, State};
use ams_results::{Error, svc};

use super::tree::{Node, Tree};
use super::{COUNTED, LockFunction, MemoryBlock, Properties};
use crate::linear::LinearMap;
use crate::resource::SystemResource;

/// A change of a range splits at most two blocks.
pub const MAX_SPARE_BLOCKS: usize = 2;

/// Memory for the blocks that a change can add.
///
/// It is allocated before anything changes, so that the change itself never fails.
#[derive(Debug)]
#[doc(alias = "KMemoryBlockManagerUpdateAllocator")]
pub struct SpareBlocks<'a> {
    resource: &'a SystemResource,
    nodes: [Option<Node>; MAX_SPARE_BLOCKS],
}

impl<'a> SpareBlocks<'a> {
    /// Reserves enough for a change, or for one that needs at most `count` blocks.
    pub fn new(resource: &'a SystemResource, count: usize) -> Result<Self, Error> {
        let mut spare = Self {
            resource,
            nodes: [None; MAX_SPARE_BLOCKS],
        };
        for node in &mut spare.nodes[..count] {
            let address = resource.allocate_block().ok_or(svc::OUT_OF_RESOURCE)?;
            *node = Some(Node(address));
        }
        Ok(spare)
    }

    fn take(&mut self) -> Node {
        let mut nodes = self.nodes.iter_mut();
        nodes
            .find_map(Option::take)
            .expect("there are enough blocks for the change")
    }

    fn put(&mut self, node: Node) {
        match self.nodes.iter_mut().find(|spare| spare.is_none()) {
            Some(spare) => *spare = Some(node),
            None => self.resource.free_block(node.0),
        }
    }
}

impl Drop for SpareBlocks<'_> {
    fn drop(&mut self) {
        for node in self.nodes.iter().flatten() {
            self.resource.free_block(node.0);
        }
    }
}

/// What a range of free memory must look like.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FreeArea {
    pub num_pages: usize,
    /// A power of two.
    pub alignment: usize,
    /// How far the start is after a multiple of the alignment.
    pub offset: usize,
    /// The number of pages that stay free on both sides.
    pub guard_pages: usize,
}

impl FreeArea {
    /// Returns the first and the last address in a region where the area can
    /// start.
    #[doc(alias = "GetRegionForFindFreeArea")]
    pub fn starts_in(
        &self,
        region: ProcessAddress,
        region_num_pages: usize,
    ) -> Option<(ProcessAddress, ProcessAddress)> {
        if self.num_pages + 2 * self.guard_pages > region_num_pages {
            return None;
        }
        let first = region + self.guard_pages * PAGE_SIZE;
        let aligned = first.align_down(self.alignment);
        let first = if first > aligned + self.offset {
            aligned.checked_add(self.alignment)? + self.offset
        } else {
            aligned + self.offset
        };

        let num_before = region_num_pages - (self.num_pages + self.guard_pages);
        let last = region + num_before * PAGE_SIZE;
        let aligned = last.align_down(self.alignment);
        let last = if aligned + self.offset > last {
            if aligned.get() < self.alignment as u64 {
                return None;
            }
            aligned - self.alignment + self.offset
        } else {
            aligned + self.offset
        };
        (first <= last).then_some((first, last))
    }
}

/// The blocks of an address space. They have no holes between them.
#[derive(Debug)]
#[doc(alias = "KMemoryBlockManager")]
pub struct BlockManager {
    memory: &'static LinearMap,
    tree: Tree,
    start: ProcessAddress,
    end: ProcessAddress,
}

impl BlockManager {
    /// Creates one free block.
    #[doc(alias = "Initialize")]
    pub fn new(
        resource: &SystemResource,
        start: ProcessAddress,
        end: ProcessAddress,
    ) -> Result<Self, Error> {
        debug_assert!(start.is_aligned(PAGE_SIZE) && end.is_aligned(PAGE_SIZE));
        let node = resource.allocate_block().ok_or(svc::OUT_OF_RESOURCE)?;
        let memory = resource.memory().linear();
        let mut tree = Tree::new(resource.memory().random().next_u64() as u32);
        let block = MemoryBlock::new(start, (end - start) / PAGE_SIZE, &Properties::FREE);
        tree.insert(memory, Node(node), &block);
        Ok(Self {
            memory,
            tree,
            start,
            end,
        })
    }

    /// Releases the memory of all blocks.
    #[doc(alias = "Finalize")]
    pub fn clear(&mut self, resource: &SystemResource) {
        while let Some(node) = self.tree.pop(self.memory) {
            resource.free_block(node.0);
        }
    }

    fn node_at(&self, address: ProcessAddress) -> (Node, MemoryBlock) {
        Walk::new(address)
            .next(self)
            .unwrap_or_else(|| panic!("there is no block at {address:?}"))
    }

    /// Returns the block that an address is in.
    #[doc(alias = "FindBlock")]
    pub fn find(&self, address: ProcessAddress) -> Option<MemoryBlock> {
        self.blocks_from(address).next()
    }

    /// Returns the block at an address and all blocks after it.
    #[doc(alias = "FindIterator")]
    pub fn blocks_from(&self, address: ProcessAddress) -> impl Iterator<Item = MemoryBlock> {
        let mut walk = Walk::new(address);
        core::iter::from_fn(move || walk.next(self).map(|(_, block)| block))
    }

    /// Returns the first free range in a region.
    #[doc(alias = "FindFreeArea")]
    pub fn find_free_area(
        &self,
        region: ProcessAddress,
        region_num_pages: usize,
        area: &FreeArea,
    ) -> Option<ProcessAddress> {
        let (first, last) = area.starts_in(region, region_num_pages)?;
        self.blocks_from(first)
            .take_while(|block| block.address <= last)
            .filter(|block| block.state == State::FREE)
            .find_map(|block| {
                let (start, end) = area.starts_in(block.address, block.num_pages())?;
                let start = start.max(first);
                (start <= last && start <= end).then_some(start)
            })
    }

    /// Cuts the block that contains `start` at the ends of a range, and returns the
    /// part that starts at `start` and does not go beyond `end`.
    fn isolate(
        &mut self,
        spare: &mut SpareBlocks<'_>,
        (node, mut block): (Node, MemoryBlock),
        start: ProcessAddress,
        end: ProcessAddress,
    ) -> (Node, MemoryBlock) {
        if block.address != start {
            let before = block.split(start);
            node.set_block(self.memory, &block);
            self.tree.insert(self.memory, spare.take(), &before);
        }
        if block.end_address() > end {
            let inside = block.split(end);
            node.set_block(self.memory, &block);
            let node = spare.take();
            self.tree.insert(self.memory, node, &inside);
            return (node, inside);
        }
        (node, block)
    }

    /// Applies a change to each block in a range that needs it.
    fn change(
        &mut self,
        spare: &mut SpareBlocks<'_>,
        address: ProcessAddress,
        num_pages: usize,
        needs_change: impl Fn(&MemoryBlock) -> bool,
        mut change: impl FnMut(&mut MemoryBlock),
    ) {
        debug_assert!(address.is_aligned(PAGE_SIZE));
        let end = address + num_pages * PAGE_SIZE;
        let mut next = address;
        while next < end {
            let (mut node, mut block) = self.node_at(next);
            if needs_change(&block) {
                (node, block) = self.isolate(spare, (node, block), next, end);
                change(&mut block);
                node.set_block(self.memory, &block);
            }
            next = block.end_address();
        }
        self.merge(spare, address, end);
    }

    /// Merges the blocks in a range, also with the ones around it.
    #[doc(alias = "CoalesceForUpdate")]
    fn merge(&mut self, spare: &mut SpareBlocks<'_>, start: ProcessAddress, end: ProcessAddress) {
        let first = if start == self.start {
            start
        } else {
            start - 1
        };
        let mut walk = Walk::new(first);
        let (mut node, mut block) = walk.next(self).expect("the range has blocks");
        while let Some((next_node, next)) = walk.next(self) {
            if block.can_merge_with(&next) {
                let removed = self.tree.remove(self.memory, next.address);
                block.append(&next);
                node.set_block(self.memory, &block);
                spare.put(removed);
            } else {
                (node, block) = (next_node, next);
            }
            if end < block.end_address() {
                break;
            }
        }
    }

    /// Gives a range new properties.
    ///
    /// `set` is added to what keeps the first block separate from the one before
    /// it, and `clear` is removed for all blocks that change.
    #[doc(alias = "Update")]
    pub fn update(
        &mut self,
        spare: &mut SpareBlocks<'_>,
        address: ProcessAddress,
        num_pages: usize,
        new: &Properties,
        set: DisableMerge,
        clear: DisableMerge,
    ) {
        debug_assert!(!new.attribute.intersects(COUNTED));
        self.change(
            spare,
            address,
            num_pages,
            |block| !block.has(new),
            |block| {
                let set = if block.address == address {
                    set
                } else {
                    DisableMerge::empty()
                };
                block.update(new, set, clear);
            },
        );
    }

    /// Gives the blocks in a range that have certain properties new ones.
    #[doc(alias = "UpdateIfMatch")]
    pub fn update_matching(
        &mut self,
        spare: &mut SpareBlocks<'_>,
        address: ProcessAddress,
        num_pages: usize,
        old: &Properties,
        new: &Properties,
        set: DisableMerge,
    ) {
        debug_assert!(!new.attribute.intersects(COUNTED));
        self.change(
            spare,
            address,
            num_pages,
            |block| block.has(old) && !block.has(new),
            |block| {
                let set = if block.address == address {
                    set
                } else {
                    DisableMerge::empty()
                };
                block.update(new, set, DisableMerge::empty());
            },
        );
    }

    /// Locks or unlocks a range.
    #[doc(alias = "UpdateLock")]
    pub fn update_lock(
        &mut self,
        spare: &mut SpareBlocks<'_>,
        address: ProcessAddress,
        num_pages: usize,
        lock: LockFunction,
        permission: Permission,
    ) {
        let end = address + num_pages * PAGE_SIZE;
        self.change(
            spare,
            address,
            num_pages,
            |_| true,
            |block| {
                let is_first = block.address == address;
                let is_last = block.end_address() == end;
                lock(block, permission, is_first, is_last);
            },
        );
    }

    /// Changes the attributes in `mask` for a range.
    #[doc(alias = "UpdateAttribute")]
    pub fn update_attribute(
        &mut self,
        spare: &mut SpareBlocks<'_>,
        address: ProcessAddress,
        num_pages: usize,
        mask: Attribute,
        attribute: Attribute,
    ) {
        debug_assert!(!mask.intersects(COUNTED));
        self.change(
            spare,
            address,
            num_pages,
            |block| block.attribute & mask != attribute,
            |block| block.0.attribute = block.attribute & !mask | attribute,
        );
    }

    /// Returns whether all blocks are in order and as large as possible.
    #[doc(alias = "CheckState")]
    pub fn is_consistent(&self) -> bool {
        let mut end = self.start;
        let mut previous: Option<MemoryBlock> = None;
        for block in self.blocks_from(self.start) {
            let is_locked = block.attribute.contains(Attribute::IPC_LOCKED);
            let is_shared = block.attribute.contains(Attribute::DEVICE_SHARED);
            if block.address != end
                || is_locked && block.ipc_lock_count == 0
                || is_shared && block.device_use_count == 0
                || previous.is_some_and(|previous| previous.can_merge_with(&block))
            {
                return false;
            }
            end = block.end_address();
            previous = Some(block);
        }
        end == self.end
    }
}

/// A way through the blocks in their order. It stays correct when blocks that it has
/// returned are removed.
struct Walk {
    next: ProcessAddress,
    /// The block at `next`, if the last search has found it too.
    node: Option<Node>,
}

impl Walk {
    fn new(start: ProcessAddress) -> Self {
        Self {
            next: start,
            node: None,
        }
    }

    fn next(&mut self, blocks: &BlockManager) -> Option<(Node, MemoryBlock)> {
        let node = match self.node.take() {
            Some(node) => node,
            None if self.next >= blocks.end => return None,
            None => {
                let (node, after) = blocks.tree.find(blocks.memory, self.next);
                self.node = after;
                node?
            }
        };
        let block = node.block(blocks.memory);
        self.next = block.end_address();
        Some((node, block))
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use ams_kern_base::simulation::Simulation;
    use ams_util::TinyMt;

    use super::*;
    use crate::testing;

    const START: u64 = 0x800_0000;
    const NUM_PAGES: usize = 256;

    fn page(index: usize) -> ProcessAddress {
        ProcessAddress::new(START) + index * PAGE_SIZE
    }

    fn properties(state: State, permission: Permission) -> Properties {
        Properties {
            state,
            permission,
            attribute: Attribute::empty(),
        }
    }

    const NORMAL: Properties = Properties {
        state: State::NORMAL,
        permission: Permission::USER_READ_WRITE,
        attribute: Attribute::empty(),
    };

    fn ranges(blocks: &BlockManager) -> Vec<(usize, usize, State)> {
        blocks
            .blocks_from(page(0))
            .map(|block| {
                let first = (block.address - page(0)) / PAGE_SIZE;
                (first, block.num_pages(), block.state)
            })
            .collect()
    }

    /// What a page should look like, without the rules for merging.
    #[derive(Clone, Copy, Debug, PartialEq)]
    struct Page {
        properties: Properties,
        original: Permission,
        num_ipc: u16,
        num_devices: u16,
    }

    #[test]
    fn blocks_split_and_merge() {
        let _simulation = Simulation::new();
        let memory = testing::memory();
        let resource = SystemResource::Application(memory);
        let mut blocks = BlockManager::new(&resource, page(0), page(NUM_PAGES)).unwrap();
        let mut spare = SpareBlocks::new(&resource, 2).unwrap();
        let none = DisableMerge::empty();
        blocks.update(&mut spare, page(10), 10, &NORMAL, none, none);
        assert_eq!(
            ranges(&blocks),
            [
                (0, 10, State::FREE),
                (10, 10, State::NORMAL),
                (20, 236, State::FREE)
            ]
        );
        drop(spare);
        let mut spare = SpareBlocks::new(&resource, 2).unwrap();
        // The first block does not merge with one before it, but with one after it.
        let separate = DisableMerge::NORMAL;
        blocks.update(&mut spare, page(20), 5, &NORMAL, separate, none);
        blocks.update(&mut spare, page(25), 5, &NORMAL, none, none);
        assert_eq!(
            ranges(&blocks)[1..3],
            [(10, 10, State::NORMAL), (20, 10, State::NORMAL)]
        );
        assert!(blocks.is_consistent());
        blocks.update(
            &mut spare,
            page(0),
            NUM_PAGES,
            &Properties::FREE,
            none,
            separate,
        );
        assert_eq!(ranges(&blocks), [(0, NUM_PAGES, State::FREE)]);
        drop(spare);
        blocks.clear(&resource);
        assert_eq!(memory.resources().application_blocks.used(), 0);
    }

    #[test]
    fn random_changes_match_a_model() {
        let _simulation = Simulation::new();
        let resource = SystemResource::Application(testing::memory());
        let mut blocks = BlockManager::new(&resource, page(0), page(NUM_PAGES)).unwrap();
        let mut model = [Page {
            properties: Properties::FREE,
            original: Permission::empty(),
            num_ipc: 0,
            num_devices: 0,
        }; NUM_PAGES];
        let mut random = TinyMt::from_seed(11);
        let mut below = move |end: usize| random.next_u32() as usize % end;
        let mut locks: Vec<(usize, usize, bool)> = Vec::new();
        let choices = [
            Properties::FREE,
            NORMAL,
            properties(State::NORMAL, Permission::USER_READ),
            properties(State::CODE_DATA, Permission::USER_READ_WRITE),
        ];
        for _ in 0..5000 {
            let first = below(NUM_PAGES);
            let count = 1 + below((NUM_PAGES - first).min(40));
            let range = first..first + count;
            let mut spare = SpareBlocks::new(&resource, 2).unwrap();
            let none = DisableMerge::empty();
            let is_locked = model[range.clone()].iter().any(|page| page.num_ipc != 0);
            match below(8) {
                0..3 if !is_locked => {
                    let new = choices[below(choices.len())];
                    let clear = DisableMerge::NORMAL;
                    blocks.update(&mut spare, page(first), count, &new, none, clear);
                    for page in &mut model[range] {
                        page.properties = new;
                    }
                }
                3 if !is_locked => {
                    let (old, new) = (choices[below(4)], choices[below(4)]);
                    // More than two blocks can match, but they were separate before.
                    blocks.update_matching(&mut spare, page(first), count, &old, &new, none);
                    for page in &mut model[range] {
                        if page.properties == old {
                            page.properties = new;
                        }
                    }
                }
                4 => {
                    let mask = Attribute::UNCACHED;
                    let new = [mask, Attribute::empty()][below(2)];
                    blocks.update_attribute(&mut spare, page(first), count, mask, new);
                    for page in &mut model[range] {
                        page.properties.attribute = new;
                    }
                }
                5 | 6 if locks.len() < 30 => {
                    let is_ipc = below(2) == 0;
                    let is_mapped = |page: &Page| page.properties.permission != Permission::empty();
                    if is_ipc && !model[range.clone()].iter().all(is_mapped) {
                        continue;
                    }
                    let lock = if is_ipc {
                        MemoryBlock::lock_for_ipc
                    } else {
                        MemoryBlock::share_with_device
                    };
                    let permission = Permission::USER_READ;
                    blocks.update_lock(&mut spare, page(first), count, lock, permission);
                    locks.push((first, count, is_ipc));
                    for page in &mut model[range] {
                        if !is_ipc {
                            page.num_devices += 1;
                            continue;
                        }
                        page.num_ipc += 1;
                        if page.num_ipc == 1 {
                            page.original = page.properties.permission;
                            page.properties.permission = permission;
                        }
                    }
                }
                _ if !locks.is_empty() => {
                    let (first, count, is_ipc) = locks.swap_remove(below(locks.len()));
                    let unlock = if is_ipc {
                        MemoryBlock::unlock_for_ipc
                    } else {
                        MemoryBlock::unshare_with_device
                    };
                    let permission = Permission::empty();
                    blocks.update_lock(&mut spare, page(first), count, unlock, permission);
                    for page in &mut model[first..first + count] {
                        if !is_ipc {
                            page.num_devices -= 1;
                            continue;
                        }
                        page.num_ipc -= 1;
                        if page.num_ipc == 0 {
                            page.properties.permission = page.original;
                            page.original = Permission::empty();
                        }
                    }
                }
                _ => {}
            }
            drop(spare);
            assert!(blocks.is_consistent());
            for (index, expected) in model.iter().enumerate() {
                let block = blocks.find(page(index)).unwrap();
                let found = Page {
                    properties: Properties {
                        state: block.state,
                        permission: block.permission,
                        attribute: block.attribute & !COUNTED,
                    },
                    original: block.original_permission,
                    num_ipc: block.ipc_lock_count,
                    num_devices: block.device_use_count,
                };
                assert_eq!(found, *expected, "page {index}");
            }
        }
        blocks.clear(&resource);
    }

    #[test]
    fn free_areas_have_guards_and_an_offset() {
        let _simulation = Simulation::new();
        let resource = SystemResource::Application(testing::memory());
        let mut blocks = BlockManager::new(&resource, page(0), page(NUM_PAGES)).unwrap();
        let mut spare = SpareBlocks::new(&resource, 2).unwrap();
        let none = DisableMerge::empty();
        blocks.update(&mut spare, page(8), 8, &NORMAL, none, none);
        let mut area = FreeArea {
            num_pages: 4,
            alignment: PAGE_SIZE,
            offset: 0,
            guard_pages: 2,
        };
        let find = |area: &FreeArea| blocks.find_free_area(page(0), NUM_PAGES, area);
        assert_eq!(find(&area), Some(page(2)));
        area.num_pages = 5;
        assert_eq!(find(&area), Some(page(18)));
        area.alignment = 16 * PAGE_SIZE;
        area.offset = 3 * PAGE_SIZE;
        assert_eq!(find(&area), Some(page(19)));
        area.num_pages = NUM_PAGES - 16 - 4;
        assert_eq!(find(&area), None);
        area.offset = 0;
        area.alignment = PAGE_SIZE;
        assert_eq!(find(&area), Some(page(18)));
        area.num_pages += 1;
        assert_eq!(find(&area), None);
        area.num_pages = NUM_PAGES;
        assert_eq!(find(&area), None);
    }

    #[test]
    fn missing_memory_is_an_error() {
        let _simulation = Simulation::new();
        let memory = testing::memory();
        let resource = SystemResource::Application(memory);
        let mut used = Vec::new();
        while let Some(block) = resource.allocate_block() {
            used.push(block);
        }
        resource.free_block(used.pop().unwrap());
        assert_eq!(
            SpareBlocks::new(&resource, 2).unwrap_err(),
            svc::OUT_OF_RESOURCE
        );
        let _spare = SpareBlocks::new(&resource, 1).unwrap();
        let error = BlockManager::new(&resource, page(0), page(1)).unwrap_err();
        assert_eq!(error, svc::OUT_OF_RESOURCE);
    }
}
