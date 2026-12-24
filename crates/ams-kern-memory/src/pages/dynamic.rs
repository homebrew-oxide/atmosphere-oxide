// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Allocators for small things that belong to the management of memory.

use core::sync::atomic::Ordering::Relaxed;

use ams_kern_base::mutex::SpinMutex;
use ams_kern_core::address::{PAGE_SIZE, PhysicalAddress};
use ams_results::{Error, svc};

use super::bitmap::Bitmap;
use crate::linear::LinearMap;
use crate::random::BitGenerator;

/// Hands out single pages from a fixed range. The pages are always zero.
#[derive(Debug)]
#[doc(alias = "KDynamicPageManager")]
pub struct DynamicPages {
    start: PhysicalAddress,
    count: usize,
    state: SpinMutex<PagesState>,
}

#[derive(Debug)]
struct PagesState {
    /// The free pages.
    free: Bitmap,
    random: BitGenerator,
    peak: usize,
}

impl DynamicPages {
    /// Takes over a range. The end of it becomes the storage for the bitmap.
    pub fn new(
        memory: &LinearMap,
        start: PhysicalAddress,
        size: usize,
        seed: u32,
    ) -> Result<Self, Error> {
        let storage_size = Bitmap::storage_size(size / PAGE_SIZE).next_multiple_of(PAGE_SIZE);
        if storage_size >= size {
            return Err(svc::OUT_OF_MEMORY);
        }
        memory.fill(start, size, 0);
        let count = (size - storage_size) / PAGE_SIZE;
        let mut free = Bitmap::new(start + count * PAGE_SIZE, count);
        for page in 0..count {
            free.set(memory, page);
        }
        Ok(Self {
            start,
            count,
            state: SpinMutex::new(PagesState {
                free,
                random: BitGenerator::new(seed),
                peak: 0,
            }),
        })
    }

    pub fn start(&self) -> PhysicalAddress {
        self.start
    }

    /// Returns the size of the range without the bitmap.
    pub fn size(&self) -> usize {
        self.count * PAGE_SIZE
    }

    /// Returns the number of pages, used or not.
    pub fn count(&self) -> usize {
        self.count
    }

    pub fn used(&self) -> usize {
        self.usage().used
    }

    #[doc(alias = "GetPeak")]
    pub fn usage(&self) -> Usage {
        let state = self.state.lock();
        Usage {
            used: self.count - state.free.count(),
            peak: state.peak,
            count: self.count,
        }
    }

    pub fn allocate(&self, memory: &LinearMap) -> Option<PhysicalAddress> {
        let mut state = self.state.lock();
        let state = &mut *state;
        let page = state.free.find(memory, Some(&mut state.random))?;
        state.free.clear(memory, page);
        state.peak = state.peak.max(self.count - state.free.count());
        Some(self.start + page * PAGE_SIZE)
    }
}

/// How much of an allocator is in use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Usage {
    pub used: usize,
    /// The most that was in use at the same time.
    pub peak: usize,
    pub count: usize,
}

/// Hands out objects of one size. It grows by one page at a time.
///
/// A free object has the address of the next one in its first word.
#[derive(Debug)]
#[doc(alias = "KDynamicSlabHeap", alias = "KDynamicResourceManager")]
pub struct DynamicSlab {
    object_size: usize,
    state: SpinMutex<SlabState>,
}

#[derive(Debug)]
struct SlabState {
    first: PhysicalAddress,
    count: usize,
    used: usize,
    peak: usize,
}

impl DynamicSlab {
    pub const fn new(object_size: usize) -> Self {
        assert!(PAGE_SIZE.is_multiple_of(object_size));
        Self {
            object_size,
            state: SpinMutex::new(SlabState {
                first: PhysicalAddress::NULL,
                count: 0,
                used: 0,
                peak: 0,
            }),
        }
    }

    /// Adds pages until there are enough objects.
    ///
    /// # Panics
    ///
    /// Panics if there are not enough pages.
    #[doc(alias = "Initialize")]
    pub fn reserve(&self, memory: &LinearMap, pages: &DynamicPages, count: usize) {
        while self.count() < count {
            let page = pages.allocate(memory).expect("there are enough pages");
            self.add_page(memory, page, 0);
        }
    }

    /// Adds the objects of a page, without the first ones.
    fn add_page(&self, memory: &LinearMap, page: PhysicalAddress, skip: usize) {
        let count = PAGE_SIZE / self.object_size;
        let mut state = self.state.lock();
        for index in skip..count {
            state.push(memory, page + index * self.object_size);
        }
        state.count += count;
    }

    /// Takes an object, with a new page if one is needed and there are `pages`. The
    /// first word is zero, and the rest is what the last owner has left.
    pub fn allocate(
        &self,
        memory: &LinearMap,
        pages: Option<&DynamicPages>,
    ) -> Option<PhysicalAddress> {
        let mut state = self.state.lock();
        let object = match state.pop(memory) {
            Some(object) => object,
            None => {
                drop(state);
                let page = pages?.allocate(memory)?;
                self.add_page(memory, page, 1);
                state = self.state.lock();
                page
            }
        };
        state.used += 1;
        state.peak = state.peak.max(state.used);
        Some(object)
    }

    pub fn free(&self, memory: &LinearMap, object: PhysicalAddress) {
        let mut state = self.state.lock();
        state.push(memory, object);
        state.used -= 1;
    }

    /// Returns the number of objects, used or not.
    pub fn count(&self) -> usize {
        self.state.lock().count
    }

    pub fn used(&self) -> usize {
        self.usage().used
    }

    #[doc(alias = "GetPeak")]
    pub fn usage(&self) -> Usage {
        let state = self.state.lock();
        Usage {
            used: state.used,
            peak: state.peak,
            count: state.count,
        }
    }
}

impl SlabState {
    fn push(&mut self, memory: &LinearMap, object: PhysicalAddress) {
        memory.word(object).store(self.first.get(), Relaxed);
        self.first = object;
    }

    fn pop(&mut self, memory: &LinearMap) -> Option<PhysicalAddress> {
        let object = self.first;
        if object.is_null() {
            return None;
        }
        self.first = PhysicalAddress::new(memory.word(object).swap(0, Relaxed));
        Some(object)
    }
}

/// Hands out pages for page tables, which can have several owners.
///
/// The number of owners matters for the tables of the memory controller. Page
/// tables of processes count their entries in the table itself.
#[derive(Debug)]
#[doc(alias = "KPageTableManager", alias = "KPageTableSlabHeap")]
pub struct TablePages {
    slab: DynamicSlab,
    start: PhysicalAddress,
    size: usize,
    counts: PhysicalAddress,
}

impl TablePages {
    /// Returns the number of bytes for the counts of a range of pages.
    #[doc(alias = "CalculateReferenceCountSize")]
    pub const fn counts_size(size: usize) -> usize {
        size / PAGE_SIZE * size_of::<u16>()
    }

    /// Creates an allocator whose pages will all come from `pages`.
    pub fn new(memory: &LinearMap, pages: &DynamicPages, counts: PhysicalAddress) -> Self {
        let size = pages.size();
        memory.fill(counts, Self::counts_size(size), 0);
        Self {
            slab: DynamicSlab::new(PAGE_SIZE),
            start: pages.start(),
            size,
            counts,
        }
    }

    pub fn slab(&self) -> &DynamicSlab {
        &self.slab
    }

    /// Returns whether a page is from here. The first tables of the kernel are not.
    #[doc(alias = "IsInPageTableHeap")]
    pub fn contains(&self, page: PhysicalAddress) -> bool {
        self.start <= page && page < self.start + self.size
    }

    fn count<'a>(
        &self,
        memory: &'a LinearMap,
        page: PhysicalAddress,
    ) -> &'a core::sync::atomic::AtomicU16 {
        assert!(self.contains(page));
        memory.half_word(self.counts + (page - self.start) / PAGE_SIZE * size_of::<u16>())
    }

    #[doc(alias = "GetRefCount")]
    pub fn references(&self, memory: &LinearMap, page: PhysicalAddress) -> u16 {
        self.count(memory, page).load(Relaxed)
    }

    /// Adds references. The caller has the lock of the page table.
    ///
    /// # Panics
    ///
    /// Panics if there are too many.
    pub fn open(&self, memory: &LinearMap, page: PhysicalAddress, count: u16) {
        let references = self.count(memory, page);
        let new = references.load(Relaxed).checked_add(count);
        references.store(new.expect("a table has few references"), Relaxed);
    }

    /// Removes references, and returns whether none are left. The caller has the
    /// lock of the page table.
    ///
    /// # Panics
    ///
    /// Panics if there are fewer.
    pub fn close(&self, memory: &LinearMap, page: PhysicalAddress, count: u16) -> bool {
        let references = self.count(memory, page);
        let new = references.load(Relaxed).checked_sub(count);
        let new = new.expect("the table has references");
        references.store(new, Relaxed);
        new == 0
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use ams_kern_base::simulation::Simulation;

    use super::*;

    const START: PhysicalAddress = PhysicalAddress::new(0x8000_0000);

    #[test]
    fn pages_are_zero_and_the_bitmap_is_not_one_of_them() {
        let _simulation = Simulation::new();
        let memory = LinearMap::simulated(START, 9 * PAGE_SIZE);
        memory.fill(START, 9 * PAGE_SIZE, 0xFF);
        let pages = DynamicPages::new(&memory, START, 9 * PAGE_SIZE, 1).unwrap();
        assert_eq!((pages.count(), pages.used()), (8, 0));
        let used: BTreeSet<_> = (0..8).map(|_| pages.allocate(&memory).unwrap()).collect();
        assert_eq!(pages.allocate(&memory), None);
        assert_eq!(used.len(), 8);
        assert!(!used.contains(&(START + 8 * PAGE_SIZE)));
        for page in &used {
            let is_zero = (0..PAGE_SIZE)
                .step_by(8)
                .all(|offset| memory.word(*page + offset).load(Relaxed) == 0);
            assert!(is_zero);
        }
        assert_eq!((pages.used(), pages.usage().peak), (8, 8));
        let error = DynamicPages::new(&memory, START, PAGE_SIZE, 1).unwrap_err();
        assert_eq!(error, svc::OUT_OF_MEMORY);
    }

    #[test]
    fn slabs_grow_with_pages() {
        let _simulation = Simulation::new();
        let memory = LinearMap::simulated(START, 4 * PAGE_SIZE);
        let pages = DynamicPages::new(&memory, START, 4 * PAGE_SIZE, 1).unwrap();
        let slab = DynamicSlab::new(PAGE_SIZE / 4);
        slab.reserve(&memory, &pages, 5);
        assert_eq!((slab.count(), slab.used(), pages.used()), (8, 0, 2));
        let mut used = BTreeSet::new();
        while let Some(object) = slab.allocate(&memory, None) {
            assert!(used.insert(object) && object.is_aligned(PAGE_SIZE / 4));
            assert_eq!(memory.word(object).load(Relaxed), 0);
        }
        assert_eq!(used.len(), 8);
        while let Some(object) = slab.allocate(&memory, Some(&pages)) {
            assert!(used.insert(object));
        }
        assert_eq!((slab.count(), slab.used(), pages.used()), (12, 12, 3));
        for object in used {
            slab.free(&memory, object);
        }
        assert_eq!((slab.count(), slab.used(), slab.usage().peak), (12, 0, 12));
    }

    #[test]
    fn tables_count_their_owners() {
        let _simulation = Simulation::new();
        let memory = LinearMap::simulated(START, 5 * PAGE_SIZE);
        let pages = DynamicPages::new(&memory, START, 4 * PAGE_SIZE, 1).unwrap();
        let tables = TablePages::new(&memory, &pages, START + 4 * PAGE_SIZE);
        let page = tables.slab().allocate(&memory, Some(&pages)).unwrap();
        assert!(tables.contains(page) && !tables.contains(START + 3 * PAGE_SIZE));
        tables.open(&memory, page, 3);
        assert!(!tables.close(&memory, page, 1));
        assert_eq!(tables.references(&memory, page), 2);
        assert!(tables.close(&memory, page, 2));
    }
}
