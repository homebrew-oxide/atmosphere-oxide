// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A search tree of memory blocks, whose nodes are in the linear map.
//!
//! Each node has a random weight, and no node has a larger one than its parent. So
//! the tree looks like one whose nodes were added in a random order, whatever a
//! process does. Upstream uses a red-black tree.

use core::sync::atomic::AtomicU64;
use core::sync::atomic::Ordering::Relaxed;

use ams_kern_core::address::{PAGE_SIZE, PhysicalAddress, ProcessAddress};
use ams_kern_core::memory::{Attribute, DisableMerge, Info, Permission, State};
use ams_util::TinyMt;

use super::MemoryBlock;
use crate::linear::LinearMap;

/// The address of a block in physical memory.
///
/// | Word | Content |
/// |---|---|
/// | 0 | Address |
/// | 1 | Number of pages, state |
/// | 2 | Permissions, attributes, counts for IPC |
/// | 3 | Counts for devices |
/// | 4 | Weight |
/// | 5, 6 | Nodes before and after this one |
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Node(pub PhysicalAddress);

const NUM_VALUES: usize = 4;
const WEIGHT: usize = 4;
const CHILDREN: [usize; 2] = [5, 6];
const NUM_WORDS: usize = 7;
const _: () = assert!(NUM_WORDS * size_of::<u64>() <= MemoryBlock::NODE_SIZE);

fn pack16(values: [u16; 4]) -> u64 {
    values
        .iter()
        .rev()
        .fold(0, |word, &value| word << 16 | u64::from(value))
}

fn unpack16(word: u64) -> [u16; 4] {
    [0, 16, 32, 48].map(|shift| (word >> shift) as u16)
}

fn to_words(block: &MemoryBlock) -> [u64; NUM_VALUES] {
    let num_pages = u32::try_from(block.num_pages()).expect("the number of pages has 32 bits");
    let bytes = |low: u8, high: u8| u16::from_le_bytes([low, high]);
    [
        block.address.get(),
        u64::from(num_pages) | u64::from(block.state.bits()) << 32,
        pack16([
            bytes(block.permission.bits(), block.original_permission.bits()),
            bytes(block.attribute.bits(), block.disable_merge.bits()),
            block.ipc_lock_count,
            block.ipc_disable_merge_count,
        ]),
        pack16([
            block.device_use_count,
            block.device_disable_merge_left_count,
            block.device_disable_merge_right_count,
            0,
        ]),
    ]
}

fn from_words(words: [u64; NUM_VALUES]) -> MemoryBlock {
    let [address, pages_and_state, ipc, device] = words;
    let [
        permissions,
        attributes,
        ipc_lock_count,
        ipc_disable_merge_count,
    ] = unpack16(ipc);
    let [permission, original_permission] = permissions.to_le_bytes();
    let [attribute, disable_merge] = attributes.to_le_bytes();
    let [device_use_count, left, right, _] = unpack16(device);
    MemoryBlock(Info {
        address: ProcessAddress::new(address),
        size: pages_and_state as u32 as usize * PAGE_SIZE,
        state: State::from_bits_retain((pages_and_state >> 32) as u32),
        permission: Permission::from_bits_retain(permission),
        attribute: Attribute::from_bits_retain(attribute),
        original_permission: Permission::from_bits_retain(original_permission),
        ipc_lock_count,
        device_use_count,
        disable_merge: DisableMerge::from_bits_retain(disable_merge),
        ipc_disable_merge_count,
        device_disable_merge_left_count: left,
        device_disable_merge_right_count: right,
    })
}

impl Node {
    // Everything here is small when the number of words is known.
    #[inline(always)]
    fn words(self, memory: &LinearMap) -> &[AtomicU64] {
        memory.long_words(self.0, NUM_WORDS)
    }

    #[inline(always)]
    fn load(self, memory: &LinearMap, word: usize) -> u64 {
        self.words(memory)[word].load(Relaxed)
    }

    #[inline(always)]
    fn store(self, memory: &LinearMap, word: usize, value: u64) {
        self.words(memory)[word].store(value, Relaxed);
    }

    fn address(self, memory: &LinearMap) -> ProcessAddress {
        ProcessAddress::new(self.load(memory, 0))
    }

    fn weight(self, memory: &LinearMap) -> u64 {
        self.load(memory, WEIGHT)
    }

    pub fn block(self, memory: &LinearMap) -> MemoryBlock {
        let words = self.words(memory);
        from_words(core::array::from_fn(|word| words[word].load(Relaxed)))
    }

    pub fn set_block(self, memory: &LinearMap, block: &MemoryBlock) {
        for (word, value) in self.words(memory).iter().zip(to_words(block)) {
            word.store(value, Relaxed);
        }
    }
}

/// Which child of a node.
#[derive(Clone, Copy, Debug)]
enum Side {
    Before,
    After,
}

/// The place where the address of a node is stored.
#[derive(Clone, Copy, Debug)]
enum Link {
    Root,
    Child(Node, Side),
}

#[derive(Debug)]
pub(super) struct Tree {
    root: Option<Node>,
    weights: TinyMt,
}

impl Tree {
    pub fn new(seed: u32) -> Self {
        Self {
            root: None,
            weights: TinyMt::from_seed(seed),
        }
    }

    fn get(&self, memory: &LinearMap, link: Link) -> Option<Node> {
        match link {
            Link::Root => self.root,
            Link::Child(parent, side) => {
                let child = PhysicalAddress::new(parent.load(memory, CHILDREN[side as usize]));
                (!child.is_null()).then_some(Node(child))
            }
        }
    }

    fn set(&mut self, memory: &LinearMap, link: Link, node: Option<Node>) {
        match link {
            Link::Root => self.root = node,
            Link::Child(parent, side) => {
                let address = node.map_or(0, |node| node.0.get());
                parent.store(memory, CHILDREN[side as usize], address);
            }
        }
    }

    /// Returns the last block that starts at or before an address, and the one after
    /// it.
    pub fn find(
        &self,
        memory: &LinearMap,
        address: ProcessAddress,
    ) -> (Option<Node>, Option<Node>) {
        let mut found = None;
        let mut after = None;
        let mut next = self.root;
        while let Some(node) = next {
            let side = if node.address(memory) <= address {
                found = Some(node);
                Side::After
            } else {
                after = Some(node);
                Side::Before
            };
            next = self.get(memory, Link::Child(node, side));
        }
        (found, after)
    }

    /// Adds a block. No other one may have the same address.
    pub fn insert(&mut self, memory: &LinearMap, node: Node, block: &MemoryBlock) {
        let weight = u64::from(self.weights.next_u32());
        let address = block.address;
        node.set_block(memory, block);
        node.store(memory, WEIGHT, weight);

        let mut link = Link::Root;
        let mut next = self.root;
        while let Some(other) = next.filter(|other| other.weight(memory) >= weight) {
            let side = if other.address(memory) < address {
                Side::After
            } else {
                Side::Before
            };
            link = Link::Child(other, side);
            next = self.get(memory, link);
        }
        self.set(memory, link, Some(node));

        // The nodes below become the ones before and after the new one.
        let mut before = Link::Child(node, Side::Before);
        let mut after = Link::Child(node, Side::After);
        while let Some(other) = next {
            if other.address(memory) < address {
                self.set(memory, before, Some(other));
                before = Link::Child(other, Side::After);
                next = self.get(memory, before);
            } else {
                self.set(memory, after, Some(other));
                after = Link::Child(other, Side::Before);
                next = self.get(memory, after);
            }
        }
        self.set(memory, before, None);
        self.set(memory, after, None);
    }

    /// Removes the block that starts at an address.
    pub fn remove(&mut self, memory: &LinearMap, address: ProcessAddress) -> Node {
        let mut link = Link::Root;
        let node = loop {
            let node = self.get(memory, link).expect("the tree has the block");
            let start = node.address(memory);
            if start == address {
                break node;
            }
            let side = if start < address {
                Side::After
            } else {
                Side::Before
            };
            link = Link::Child(node, side);
        };

        let mut before = self.get(memory, Link::Child(node, Side::Before));
        let mut after = self.get(memory, Link::Child(node, Side::After));
        while let (Some(left), Some(right)) = (before, after) {
            if left.weight(memory) >= right.weight(memory) {
                self.set(memory, link, Some(left));
                link = Link::Child(left, Side::After);
                before = self.get(memory, link);
            } else {
                self.set(memory, link, Some(right));
                link = Link::Child(right, Side::Before);
                after = self.get(memory, link);
            }
        }
        self.set(memory, link, before.or(after));
        node
    }

    /// Removes any block.
    pub fn pop(&mut self, memory: &LinearMap) -> Option<Node> {
        let address = self.root?.address(memory);
        Some(self.remove(memory, address))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    const START: PhysicalAddress = PhysicalAddress::new(0x8000_0000);

    fn block(address: u64) -> MemoryBlock {
        let properties = crate::blocks::Properties {
            state: State::NORMAL,
            permission: Permission::USER_READ_WRITE,
            attribute: Attribute::UNCACHED,
        };
        MemoryBlock::new(ProcessAddress::new(address), 1, &properties)
    }

    fn depth(tree: &Tree, memory: &LinearMap, node: Option<Node>) -> usize {
        node.map_or(0, |node| {
            let child = |side| depth(tree, memory, tree.get(memory, Link::Child(node, side)));
            1 + child(Side::Before).max(child(Side::After))
        })
    }

    #[test]
    fn blocks_keep_all_values() {
        let mut block = block(0x7F_FFFF_F000);
        block.0.size = 0x1_2345 * PAGE_SIZE;
        block.0.original_permission = Permission::USER_READ;
        block.0.ipc_lock_count = 0x1111;
        block.0.device_use_count = 0x2222;
        block.0.disable_merge = DisableMerge::IPC_LEFT;
        block.0.ipc_disable_merge_count = 0x3333;
        block.0.device_disable_merge_left_count = 0x4444;
        block.0.device_disable_merge_right_count = 0x5555;
        assert_eq!(from_words(to_words(&block)), block);
    }

    #[test]
    fn the_tree_matches_a_map() {
        const COUNT: usize = 1000;
        let memory = LinearMap::simulated(START, COUNT.next_multiple_of(64) * 64);
        let mut free: std::vec::Vec<_> = (0..COUNT).map(|index| Node(START + index * 64)).collect();
        let mut model = BTreeMap::new();
        let mut random = TinyMt::from_seed(1);
        let mut tree = Tree::new(2);
        for step in 0..20_000 {
            let address = u64::from(random.next_u32() % 4096) << 12;
            let key = ProcessAddress::new(address);
            let found = tree.find(&memory, key);
            let expected = model.range(..=address).next_back().map(|(_, &node)| node);
            let after = model.range(address + 1..).next().map(|(_, &node)| node);
            assert_eq!(found, (expected, after));
            let is_growing = step % 4000 < 2000;
            if let Some(&node) = model.get(&address) {
                if !is_growing {
                    assert_eq!(tree.remove(&memory, key), node);
                    model.remove(&address);
                    free.push(node);
                }
            } else if let Some(node) = free.pop() {
                tree.insert(&memory, node, &block(address));
                assert_eq!(node.block(&memory), block(address));
                model.insert(address, node);
            }
        }
        // Blocks in order are the usual case, and the worst one for a simple tree.
        while tree.pop(&memory).is_some() {}
        for index in 0..COUNT {
            let node = Node(START + index * 64);
            tree.insert(&memory, node, &block(index as u64 * 0x1000));
        }
        assert!(depth(&tree, &memory, tree.root) < 40);
    }
}
