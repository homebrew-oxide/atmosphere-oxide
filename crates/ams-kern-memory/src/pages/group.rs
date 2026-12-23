// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::borrow::Borrow;
use core::mem;
use core::sync::atomic::Ordering::Relaxed;

use ams_kern_core::address::{PAGE_SIZE, PhysicalAddress};
use ams_results::{Error, svc};

use crate::linear::LinearMap;
use crate::memory::KernelMemory;
use crate::pages::manager::Placement;
use crate::resource::SystemResource;

/// Pages that are next to each other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "KBlockInfo")]
pub struct PageRange {
    pub start: PhysicalAddress,
    pub num_pages: usize,
}

impl PageRange {
    /// The size of an entry in memory, see [`Node`].
    pub(crate) const NODE_SIZE: usize = 0x10;

    pub fn size(&self) -> usize {
        self.num_pages * PAGE_SIZE
    }

    pub fn end(&self) -> PhysicalAddress {
        self.start + self.size()
    }
}

/// Pages next to each other with a reference to each of them.
#[derive(Debug)]
#[must_use = "the references are removed when this is dropped"]
pub struct OpenRange {
    memory: &'static KernelMemory,
    pages: PageRange,
}

impl OpenRange {
    /// Adds a reference to each page. All of them must have one already.
    pub fn open(memory: &'static KernelMemory, pages: PageRange) -> Self {
        memory.manager().open(pages.start, pages.num_pages);
        Self { memory, pages }
    }

    /// Takes a page from a pool.
    pub fn allocate_page(memory: &'static KernelMemory, placement: Placement) -> Option<Self> {
        let start = memory.manager().allocate_contiguous(1, 1, placement)?;
        let pages = PageRange {
            start,
            num_pages: 1,
        };
        Some(Self { memory, pages })
    }

    pub fn pages(&self) -> PageRange {
        self.pages
    }
}

impl Drop for OpenRange {
    fn drop(&mut self) {
        let PageRange { start, num_pages } = self.pages;
        self.memory.manager().close(start, num_pages);
    }
}

/// A range in the list of a group. The first word has the number of the first page
/// and the number of pages, and the second one is the address of the next node.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Node(PhysicalAddress);

impl Node {
    fn range(self, memory: &LinearMap) -> PageRange {
        let word = memory.word(self.0).load(Relaxed);
        PageRange {
            start: PhysicalAddress::new(u64::from(word as u32) * PAGE_SIZE as u64),
            num_pages: (word >> 32) as usize,
        }
    }

    fn set_range(self, memory: &LinearMap, range: PageRange) {
        let start = u32::try_from(range.start.get() / PAGE_SIZE as u64);
        let start = start.expect("the page number has 32 bits");
        let word = u64::from(start) | (range.num_pages as u64) << 32;
        memory.word(self.0).store(word, Relaxed);
    }

    fn next(self, memory: &LinearMap) -> Option<Self> {
        let next = PhysicalAddress::new(memory.word(self.0 + 8).load(Relaxed));
        (!next.is_null()).then_some(Self(next))
    }

    fn set_next(self, memory: &LinearMap, next: Option<Self>) {
        let next = next.map_or(0, |next| next.0.get());
        memory.word(self.0 + 8).store(next, Relaxed);
    }
}

/// A list of pages in a certain order, for example of a shared memory.
///
/// It says nothing about references to the pages. [`OpenPages`] has them.
#[derive(Debug)]
#[doc(alias = "KPageGroup")]
pub struct PageGroup {
    resource: SystemResource,
    first: Option<Node>,
    last: Option<Node>,
}

impl PageGroup {
    /// Creates a list without pages. Its nodes come from `resource`.
    pub fn new(resource: &SystemResource) -> Self {
        Self {
            resource: resource.clone(),
            first: None,
            last: None,
        }
    }

    fn memory(&self) -> &'static LinearMap {
        self.resource.memory().linear()
    }

    fn nodes_from(&self, first: Option<Node>) -> impl Iterator<Item = Node> + use<> {
        let memory = self.memory();
        core::iter::successors(first, move |node| node.next(memory))
    }

    #[doc(alias = "empty")]
    pub fn is_empty(&self) -> bool {
        self.first.is_none()
    }

    pub fn blocks(&self) -> impl Iterator<Item = PageRange> + use<> {
        let memory = self.memory();
        self.nodes_from(self.first)
            .map(move |node| node.range(memory))
    }

    #[doc(alias = "GetNumPages")]
    pub fn num_pages(&self) -> usize {
        self.blocks().map(|block| block.num_pages).sum()
    }

    /// Adds pages at the end.
    #[doc(alias = "AddBlock")]
    pub fn add(&mut self, start: PhysicalAddress, num_pages: usize) -> Result<(), Error> {
        if num_pages == 0 {
            return Ok(());
        }
        let memory = self.memory();
        if let Some(last) = self.last {
            let range = last.range(memory);
            if range.end() == start {
                let num_pages = range.num_pages + num_pages;
                last.set_range(memory, PageRange { num_pages, ..range });
                return Ok(());
            }
        }
        let node = self
            .resource
            .allocate_block_info()
            .ok_or(svc::OUT_OF_RESOURCE)?;
        let node = Node(node);
        node.set_range(memory, PageRange { start, num_pages });
        node.set_next(memory, None);
        match self.last {
            Some(last) => last.set_next(memory, Some(node)),
            None => self.first = Some(node),
        }
        self.last = Some(node);
        Ok(())
    }

    /// Adds a part of this list to another one. After an error that one is as
    /// before.
    ///
    /// # Panics
    ///
    /// Panics if the part is not completely in this list.
    pub fn copy_range_to(
        &self,
        other: &mut PageGroup,
        offset: usize,
        size: usize,
    ) -> Result<(), Error> {
        let memory = other.memory();
        let old_last = other.last.map(|last| (last, last.range(memory)));
        let mut skip = offset;
        let mut remaining = size;
        for block in self.blocks() {
            if remaining == 0 {
                break;
            }
            if skip >= block.size() {
                skip -= block.size();
                continue;
            }
            let size = remaining.min(block.size() - skip);
            if let Err(error) = other.add(block.start + skip, size / PAGE_SIZE) {
                other.truncate(old_last);
                return Err(error);
            }
            skip = 0;
            remaining -= size;
        }
        assert_eq!(remaining, 0, "the group has fewer pages");
        Ok(())
    }

    /// Makes a node the last one again.
    fn truncate(&mut self, last: Option<(Node, PageRange)>) {
        let memory = self.memory();
        let mut next = match last {
            Some((last, range)) => {
                let next = last.next(memory);
                last.set_range(memory, range);
                last.set_next(memory, None);
                next
            }
            None => self.first.take(),
        };
        self.last = last.map(|(last, _)| last);
        while let Some(node) = next {
            next = node.next(memory);
            self.resource.free_block_info(node.0);
        }
    }

    /// Removes all pages from the list.
    #[doc(alias = "Finalize")]
    pub fn clear(&mut self) {
        self.truncate(None);
    }

    /// Adds a reference to all pages until the guard is dropped.
    #[doc(alias = "KPageGroup::Open", alias = "KScopedPageGroup")]
    pub fn open(&self) -> OpenPages<&Self> {
        OpenPages::open(self)
    }

    /// Adds the first reference to all pages until the guard is dropped.
    #[doc(alias = "OpenFirst")]
    pub fn open_first(&self) -> OpenPages<&Self> {
        for block in self.blocks() {
            self.resource
                .memory()
                .manager()
                .open_first(block.start, block.num_pages);
        }
        OpenPages::adopt(self)
    }

    fn close(&self) {
        for block in self.blocks() {
            self.resource
                .memory()
                .manager()
                .close(block.start, block.num_pages);
        }
    }
}

impl Drop for PageGroup {
    fn drop(&mut self) {
        self.clear();
    }
}

/// A group whose pages have no references yet. They are free again when this is
/// dropped.
#[derive(Debug)]
#[must_use = "the pages are free again when this is dropped"]
pub struct NewPages(PageGroup);

impl NewPages {
    /// Takes over pages from an allocation.
    pub fn adopt(group: PageGroup) -> Self {
        Self(group)
    }

    /// Leaves the pages to the caller.
    pub fn into_group(mut self) -> PageGroup {
        let empty = PageGroup::new(&self.0.resource);
        mem::replace(&mut self.0, empty)
    }

    /// Moves pages to the end of another group. After an error, each page is in one
    /// of the two.
    ///
    /// # Panics
    ///
    /// Panics if there are not enough pages.
    pub fn move_to(&mut self, other: &mut Self, num_pages: usize) -> Result<(), Error> {
        let memory = self.0.memory();
        let mut remaining = num_pages;
        while remaining > 0 {
            let first = self.0.first.expect("there are enough pages");
            let range = first.range(memory);
            let num_pages = range.num_pages - range.num_pages.min(remaining);
            let rest = PageRange { num_pages, ..range };
            let count = range.num_pages - num_pages;
            other.0.add(rest.end(), count)?;
            remaining -= count;
            if num_pages > 0 {
                first.set_range(memory, rest);
                continue;
            }
            self.0.first = first.next(memory);
            if self.0.first.is_none() {
                self.0.last = None;
            }
            self.0.resource.free_block_info(first.0);
        }
        Ok(())
    }
}

impl Drop for NewPages {
    fn drop(&mut self) {
        drop(self.0.open_first());
    }
}

/// Compares the pages and their order.
impl PartialEq for PageGroup {
    fn eq(&self, other: &Self) -> bool {
        self.blocks().eq(other.blocks())
    }
}

/// A group with a reference to each of its pages.
#[derive(Debug)]
#[doc(alias = "CloseAndReset")]
#[must_use = "the references are removed when this is dropped"]
pub struct OpenPages<G: Borrow<PageGroup>> {
    group: G,
    is_open: bool,
}

impl<G: Borrow<PageGroup>> OpenPages<G> {
    /// Adds a reference to each page. All of them must have one already.
    pub fn open(group: G) -> Self {
        let pages = group.borrow();
        for block in pages.blocks() {
            pages
                .resource
                .memory()
                .manager()
                .open(block.start, block.num_pages);
        }
        Self::adopt(group)
    }

    /// Takes over references that the caller has.
    pub fn adopt(group: G) -> Self {
        Self {
            group,
            is_open: true,
        }
    }

    pub fn group(&self) -> &PageGroup {
        self.group.borrow()
    }

    /// Leaves the references to something else, for example to a page table.
    #[doc(alias = "CancelClose")]
    pub fn leave_open(mut self) {
        self.is_open = false;
    }
}

impl OpenPages<PageGroup> {
    /// Takes over a reference to more pages. After an error, the caller still has
    /// it.
    pub fn add(&mut self, start: PhysicalAddress, num_pages: usize) -> Result<(), Error> {
        self.group.add(start, num_pages)
    }
}

impl<G: Borrow<PageGroup>> Drop for OpenPages<G> {
    fn drop(&mut self) {
        if self.is_open {
            self.group.borrow().close();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use ams_kern_base::simulation::Simulation;

    use super::*;
    use crate::pages::manager::Pool;
    use crate::testing;

    fn page(index: usize) -> PhysicalAddress {
        testing::POOL_START + index * PAGE_SIZE
    }

    fn list(group: &PageGroup) -> Vec<(PhysicalAddress, usize)> {
        let blocks = group.blocks();
        blocks.map(|block| (block.start, block.num_pages)).collect()
    }

    #[test]
    fn neighbors_become_one_block() {
        let _simulation = Simulation::new();
        let resource = SystemResource::System(testing::memory());
        let mut group = PageGroup::new(&resource);
        for (start, num_pages) in [(4, 2), (6, 1), (3, 1), (0, 0), (9, 5)] {
            group.add(page(start), num_pages).unwrap();
        }
        assert_eq!(list(&group), [(page(4), 3), (page(3), 1), (page(9), 5)]);
        assert_eq!(group.num_pages(), 9);

        let mut part = PageGroup::new(&resource);
        part.add(page(5), 1).unwrap();
        group
            .copy_range_to(&mut part, 2 * PAGE_SIZE, 4 * PAGE_SIZE)
            .unwrap();
        assert_eq!(list(&part), [(page(5), 2), (page(3), 1), (page(9), 2)]);
        assert_ne!(group, part);
        part.clear();
        group.copy_range_to(&mut part, 0, 9 * PAGE_SIZE).unwrap();
        assert_eq!(group, part);
    }

    #[test]
    fn a_failed_copy_changes_nothing() {
        let _simulation = Simulation::new();
        let memory = testing::memory();
        let resource = SystemResource::System(memory);
        let mut group = PageGroup::new(&resource);
        for index in 0..10 {
            group.add(page(index * 2), 1).unwrap();
        }
        let mut other = PageGroup::new(&resource);
        other.add(page(99), 1).unwrap();
        let infos = &memory.resources().block_infos;
        let mut nodes: Vec<_> =
            core::iter::from_fn(|| infos.allocate(memory.linear(), None)).collect();
        for node in nodes.drain(..5) {
            infos.free(memory.linear(), node);
        }
        let used = infos.used();
        // The first page extends the block that is already there.
        group.copy_range_to(&mut other, 0, PAGE_SIZE).unwrap();
        let result = group.copy_range_to(&mut other, 0, 10 * PAGE_SIZE);
        assert_eq!(result, Err(svc::OUT_OF_RESOURCE));
        assert_eq!(list(&other), [(page(99), 1), (page(0), 1)]);
        drop(other);
        assert_eq!(infos.used(), used - 1);
        drop(group);
        assert_eq!(infos.used(), used - 11);
    }

    #[test]
    fn guards_hold_references() {
        let _simulation = Simulation::new();
        let memory = testing::memory();
        let manager = memory.manager();
        let mut group = PageGroup::new(&SystemResource::System(memory));
        manager
            .allocate_for_process(&mut group, 5, Pool::Applet.into(), 1, 0)
            .unwrap();
        let used = || manager.pool_size(Pool::Applet) - manager.pool_free_size(Pool::Applet);
        let owned = group.open_first();
        let more = group.open();
        drop(owned);
        assert_eq!(used(), 5 * PAGE_SIZE);
        more.leave_open();
        assert_eq!(used(), 5 * PAGE_SIZE);
        drop(OpenPages::adopt(&group));
        assert_eq!(used(), 0);
    }
}
