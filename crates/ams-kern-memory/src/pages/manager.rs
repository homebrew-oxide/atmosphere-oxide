// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::ops::Range;
use core::sync::atomic::Ordering::Relaxed;

use ams_kern_arch::SetOnce;
use ams_kern_base::mutex::{LightMutex, LightMutexGuard};
use ams_kern_core::address::{PAGE_SIZE, PhysicalAddress};
use ams_results::{Error, svc};

use super::group::PageGroup;
use super::heap::{self, PageHeap};
use crate::layout::Layout;
use crate::layout::region::{Region, RegionType};
use crate::linear::LinearMap;
use crate::random::Random;

const WORD_BITS: usize = u64::BITS as usize;

/// A part of the memory that is reserved for some of the processes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "KMemoryManager::Pool")]
pub enum Pool {
    Application = 0,
    Applet = 1,
    System = 2,
    SystemNonSecure = 3,
}

impl Pool {
    pub const COUNT: usize = 4;
    pub const ALL: [Self; Self::COUNT] = [
        Self::Application,
        Self::Applet,
        Self::System,
        Self::SystemNonSecure,
    ];

    /// The pool that was for everything else before there were four.
    pub const UNSAFE: Self = Self::Application;
    /// The pool that devices cannot reach on their own.
    pub const SECURE: Self = Self::System;

    #[doc(alias = "GetPoolFromMemoryRegionType")]
    fn of_region(region: &Region) -> Self {
        let is = |base| region.region_type.is_derived_from(base);
        if is(RegionType::DRAM_APPLICATION_POOL) {
            Self::Application
        } else if is(RegionType::DRAM_APPLET_POOL) {
            Self::Applet
        } else if is(RegionType::DRAM_SYSTEM_POOL) {
            Self::System
        } else if is(RegionType::DRAM_SYSTEM_NON_SECURE_POOL) {
            Self::SystemNonSecure
        } else {
            panic!("the region {region:?} is not a pool");
        }
    }
}

/// Which of the ranges of a pool is used first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[doc(alias = "KMemoryManager::Direction")]
pub enum Direction {
    #[default]
    FromFront,
    FromBack,
}

/// Where new pages come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "EncodeOption")]
pub struct Placement {
    pub pool: Pool,
    pub direction: Direction,
}

impl From<Pool> for Placement {
    fn from(pool: Pool) -> Self {
        Self {
            pool,
            direction: Direction::FromFront,
        }
    }
}

/// The largest number of separate ranges in all pools.
#[doc(alias = "MaxManagerCount")]
pub const MAX_RANGES: usize = 10;

/// All pages that processes can use, with the number of references to each.
///
/// A page is free when it has no references.
#[derive(Debug)]
#[doc(alias = "KMemoryManager")]
pub struct MemoryManager {
    setup: SetOnce<Setup>,
    pools: [LightMutex<PoolState>; Pool::COUNT],
}

#[derive(Debug)]
struct Setup {
    memory: &'static LinearMap,
    ranges: [Option<PoolRange>; MAX_RANGES],
}

/// The part of a [`Manager`] that never changes.
#[derive(Clone, Copy, Debug)]
struct PoolRange {
    start: PhysicalAddress,
    end: PhysicalAddress,
    pool: Pool,
    /// Has a bit for each page that the optimized process has used before.
    optimized_map: PhysicalAddress,
    index: usize,
}

#[derive(Debug)]
struct PoolState {
    managers: [Option<Manager>; MAX_RANGES],
    /// A process that gets its old pages back without clearing them.
    optimized_process: Option<u64>,
}

#[derive(Debug)]
struct Manager {
    heap: PageHeap,
    optimized_map: PhysicalAddress,
    /// Has 16 bits for each page.
    references: PhysicalAddress,
}

const fn optimized_map_size(size: usize) -> usize {
    (size / PAGE_SIZE).div_ceil(WORD_BITS) * size_of::<u64>()
}

/// Returns the size of the map and the counts in front of the page heap.
const fn tracking_size(size: usize) -> usize {
    (optimized_map_size(size) + size / PAGE_SIZE * size_of::<u16>()).next_multiple_of(PAGE_SIZE)
}

/// Returns the number of bytes to manage a range of a size.
#[doc(alias = "CalculateManagementOverheadSize")]
pub fn management_size(size: usize) -> usize {
    tracking_size(size) + PageHeap::storage_size(size)
}

impl PoolRange {
    fn contains(&self, address: PhysicalAddress) -> bool {
        self.start <= address && address < self.end
    }

    /// Returns the word and the bit of a page in the map for the optimized process.
    fn optimized_bit<'a>(
        &self,
        memory: &'a LinearMap,
        page: PhysicalAddress,
    ) -> (&'a core::sync::atomic::AtomicU64, u64) {
        optimized_bit(memory, self.optimized_map, (page - self.start) / PAGE_SIZE)
    }
}

fn optimized_bit(
    memory: &LinearMap,
    map: PhysicalAddress,
    index: usize,
) -> (&core::sync::atomic::AtomicU64, u64) {
    let word = memory.word(map + index / WORD_BITS * size_of::<u64>());
    (word, 1 << (index % WORD_BITS))
}

impl Manager {
    /// Remembers whether the pages belong to the optimized process.
    #[doc(
        alias = "TrackOptimizedAllocation",
        alias = "TrackUnoptimizedAllocation"
    )]
    fn set_optimized(
        &mut self,
        memory: &LinearMap,
        start: PhysicalAddress,
        num_pages: usize,
        is_optimized: bool,
    ) {
        let first = self.heap.page_index(start);
        for index in first..first + num_pages {
            let (word, bit) = optimized_bit(memory, self.optimized_map, index);
            let old = word.load(Relaxed);
            let new = if is_optimized { old | bit } else { old & !bit };
            word.store(new, Relaxed);
        }
    }

    fn references<'a>(
        &self,
        memory: &'a LinearMap,
        index: usize,
    ) -> &'a core::sync::atomic::AtomicU16 {
        memory.half_word(self.references + index * size_of::<u16>())
    }

    /// Adds a reference to pages, which must have no other one if `is_first` is set
    /// and at least one if not.
    fn open(
        &mut self,
        memory: &LinearMap,
        start: PhysicalAddress,
        num_pages: usize,
        is_first: bool,
    ) {
        let first = self.heap.page_index(start);
        for index in first..first + num_pages {
            let references = self.references(memory, index);
            let old = references.load(Relaxed);
            assert_eq!(old == 0, is_first, "the page has {old} references");
            references.store(
                old.checked_add(1).expect("a page has few references"),
                Relaxed,
            );
        }
    }

    fn close(&mut self, memory: &LinearMap, start: PhysicalAddress, num_pages: usize) {
        let first = self.heap.page_index(start);
        // Neighboring pages become free together, because that is faster.
        let mut num_free = 0;
        for index in first..first + num_pages {
            let references = self.references(memory, index);
            let new = references.load(Relaxed).checked_sub(1);
            let new = new.expect("the page has references");
            references.store(new, Relaxed);
            if new == 0 {
                num_free += 1;
            } else {
                let end = start + (index - first) * PAGE_SIZE;
                self.heap.free(memory, end - num_free * PAGE_SIZE, num_free);
                num_free = 0;
            }
        }
        let end = start + num_pages * PAGE_SIZE;
        self.heap.free(memory, end - num_free * PAGE_SIZE, num_free);
    }
}

impl PoolState {
    fn managers(&mut self) -> impl DoubleEndedIterator<Item = &mut Manager> {
        self.managers.iter_mut().flatten()
    }

    fn at(&mut self, direction: Direction, index: usize) -> Option<&mut Manager> {
        match direction {
            Direction::FromFront => self.managers().nth(index),
            Direction::FromBack => self.managers().rev().nth(index),
        }
    }

    fn manager(&mut self, range: &PoolRange) -> &mut Manager {
        self.managers[range.index]
            .as_mut()
            .expect("each range has a manager")
    }

    fn num_free_pages(&mut self) -> usize {
        self.managers()
            .map(|manager| manager.heap.num_free_pages())
            .sum()
    }
}

impl MemoryManager {
    pub const fn new() -> Self {
        Self {
            setup: SetOnce::new(),
            pools: [const {
                LightMutex::new(PoolState {
                    managers: [const { None }; MAX_RANGES],
                    optimized_process: None,
                })
            }; Pool::COUNT],
        }
    }

    /// Makes the memory of all pools free, except for `reserved`, whose pages get
    /// their first reference.
    ///
    /// The attributes of a pool region in the layout are the number of its range.
    ///
    /// # Panics
    ///
    /// Panics if the layout is wrong.
    pub fn initialize(
        &self,
        memory: &'static LinearMap,
        layout: &Layout,
        reserved: Range<PhysicalAddress>,
        random: &Random,
    ) {
        let regions = layout.physical_regions.regions();
        let management = layout
            .physical_regions
            .find_type(RegionType::DRAM_POOL_MANAGEMENT)
            .expect("there is memory to manage the pools");
        let mut next = PhysicalAddress::new(management.start);
        let management_end = next + management.size();
        memory.fill(next, management.size(), 0);
        let is_pool = |it: &&Region| it.region_type.is_derived_from(RegionType::DRAM_USER_POOL);
        let mut ranges = [None; MAX_RANGES];
        let mut num_in_pool = [0; Pool::COUNT];
        for (number, range) in ranges.iter_mut().enumerate() {
            let mut parts = regions
                .iter()
                .filter(is_pool)
                .filter(|region| region.attributes as usize == number);
            let Some(first) = parts.next() else {
                break;
            };
            let pool = Pool::of_region(first);
            let end = parts.fold(first.end(), |end, region| {
                assert_eq!(region.start, end, "the range has a hole");
                assert_eq!(Pool::of_region(region), pool);
                region.end()
            });
            let start = PhysicalAddress::new(first.start);
            let end = PhysicalAddress::new(end);
            let size = end - start;
            let optimized_map = next;
            next += management_size(size);
            assert!(next <= management_end, "the management region is too small");
            let index = num_in_pool[pool as usize];
            num_in_pool[pool as usize] += 1;
            *range = Some(PoolRange {
                start,
                end,
                pool,
                optimized_map,
                index,
            });
            let storage = optimized_map + tracking_size(size);
            self.pools[pool as usize].lock().managers[index] = Some(Manager {
                heap: PageHeap::new(start, size, storage, random.next_u64() as u32),
                optimized_map,
                references: optimized_map + optimized_map_size(size),
            });
        }
        self.setup.set(Setup { memory, ranges });

        for region in regions.iter().filter(is_pool) {
            let start = PhysicalAddress::new(region.start);
            let end = PhysicalAddress::new(region.end());
            let free = |start: PhysicalAddress, end: PhysicalAddress| {
                self.for_each_part(
                    start,
                    (end - start) / PAGE_SIZE,
                    |pool, range, start, count| {
                        pool.manager(range).heap.free(memory, start, count);
                    },
                );
            };
            if start <= reserved.start && reserved.end <= end && !reserved.is_empty() {
                free(start, reserved.start);
                free(reserved.end, end);
                self.open_first(reserved.start, (reserved.end - reserved.start) / PAGE_SIZE);
            } else {
                assert!(
                    reserved.is_empty() || end <= reserved.start || reserved.end <= start,
                    "the reserved memory is only partly in a region"
                );
                free(start, end);
            }
        }
    }

    fn setup(&self) -> &Setup {
        self.setup.get().expect("the memory manager is initialized")
    }

    fn range_of(&self, address: PhysicalAddress) -> &PoolRange {
        self.setup()
            .ranges
            .iter()
            .flatten()
            .find(|range| range.contains(address))
            .unwrap_or_else(|| panic!("{address:?} is not in a pool"))
    }

    /// Splits pages where a range ends.
    fn parts(
        &self,
        start: PhysicalAddress,
        num_pages: usize,
    ) -> impl Iterator<Item = (&PoolRange, PhysicalAddress, usize)> {
        let mut next = start;
        let mut remaining = num_pages;
        core::iter::from_fn(move || {
            if remaining == 0 {
                return None;
            }
            let range = self.range_of(next);
            let count = remaining.min((range.end - next) / PAGE_SIZE);
            let part = (range, next, count);
            next += count * PAGE_SIZE;
            remaining -= count;
            Some(part)
        })
    }

    fn for_each_part(
        &self,
        start: PhysicalAddress,
        num_pages: usize,
        mut apply: impl FnMut(&mut PoolState, &PoolRange, PhysicalAddress, usize),
    ) {
        for (range, start, count) in self.parts(start, num_pages) {
            apply(&mut self.lock(range.pool), range, start, count);
        }
    }

    fn lock(&self, pool: Pool) -> LightMutexGuard<'_, PoolState> {
        self.pools[pool as usize].lock()
    }

    /// Returns the pool of a page.
    ///
    /// # Panics
    ///
    /// Panics if the page is not in a pool, here and in all functions below.
    #[doc(alias = "GetPool")]
    pub fn pool_of(&self, address: PhysicalAddress) -> Pool {
        self.range_of(address).pool
    }

    /// Returns whether all pages are in pools.
    #[doc(alias = "IsHeapPhysicalAddress")]
    pub fn contains(&self, address: PhysicalAddress, size: usize) -> bool {
        let Some(end) = address.checked_add(size) else {
            return false;
        };
        let mut next = address;
        loop {
            let ranges = &self.setup().ranges;
            let Some(range) = ranges.iter().flatten().find(|range| range.contains(next)) else {
                return false;
            };
            if end <= range.end {
                return true;
            }
            next = range.end;
        }
    }

    /// Adds a reference to pages that have at least one.
    ///
    /// # Panics
    ///
    /// Panics if one of the pages is free.
    pub fn open(&self, start: PhysicalAddress, num_pages: usize) {
        let memory = self.setup().memory;
        self.for_each_part(start, num_pages, |pool, range, start, count| {
            pool.manager(range).open(memory, start, count, false);
        });
    }

    /// Adds the first reference to pages.
    ///
    /// # Panics
    ///
    /// Panics if one of the pages has references.
    pub fn open_first(&self, start: PhysicalAddress, num_pages: usize) {
        let memory = self.setup().memory;
        self.for_each_part(start, num_pages, |pool, range, start, count| {
            pool.manager(range).open(memory, start, count, true);
        });
    }

    /// Removes a reference from pages. A page without references is free.
    ///
    /// # Panics
    ///
    /// Panics if one of the pages has none.
    pub fn close(&self, start: PhysicalAddress, num_pages: usize) {
        let memory = self.setup().memory;
        self.for_each_part(start, num_pages, |pool, range, start, count| {
            pool.manager(range).close(memory, start, count);
        });
    }

    /// Takes pages that are next to each other, and opens the first reference.
    #[doc(alias = "AllocateAndOpenContinuous")]
    pub fn allocate_contiguous(
        &self,
        num_pages: usize,
        align_pages: usize,
        placement: Placement,
    ) -> Option<PhysicalAddress> {
        if num_pages == 0 {
            return None;
        }
        let memory = self.setup().memory;
        let mut pool = self.lock(placement.pool);
        let has_optimized = pool.optimized_process.is_some();
        let mut index = 0;
        while let Some(manager) = pool.at(placement.direction, index) {
            let block = manager
                .heap
                .allocate_aligned(memory, num_pages, align_pages);
            if let Some(block) = block {
                if has_optimized {
                    manager.set_optimized(memory, block, num_pages, false);
                }
                manager.open(memory, block, num_pages, true);
                return Some(block);
            }
            index += 1;
        }
        None
    }

    /// Fills an empty group with blocks. The pages have no references yet.
    #[doc(alias = "AllocatePageGroupImpl")]
    fn allocate_group(
        &self,
        pool: &mut PoolState,
        group: &mut PageGroup,
        num_pages: usize,
        direction: Direction,
        is_random: bool,
        min_index: usize,
    ) -> Result<(), Error> {
        let memory = self.setup().memory;
        let mut remaining = num_pages;
        let mut fill = || {
            let largest = heap::block_index(num_pages).ok_or(svc::OUT_OF_MEMORY)?;
            for size_index in (min_index..=largest).rev() {
                let pages_per_block = heap::pages_per_block(size_index);
                let mut index = 0;
                while let Some(manager) = pool.at(direction, index) {
                    while remaining >= pages_per_block {
                        let block = if is_random {
                            manager.heap.allocate_random(memory, size_index)
                        } else {
                            manager.heap.allocate_first(memory, size_index)
                        };
                        let Some(block) = block else {
                            break;
                        };
                        group.add(block, pages_per_block).inspect_err(|_| {
                            manager.heap.free(memory, block, pages_per_block);
                        })?;
                        remaining -= pages_per_block;
                    }
                    index += 1;
                }
            }
            if remaining == 0 {
                Ok(())
            } else {
                Err(svc::OUT_OF_MEMORY)
            }
        };
        fill().inspect_err(|_| {
            for block in group.blocks() {
                for (range, start, count) in self.parts(block.start, block.num_pages) {
                    pool.manager(range).heap.free(memory, start, count);
                }
            }
            group.clear();
        })
    }

    /// Fills an empty group with random blocks, and opens the first reference.
    #[doc(alias = "AllocateAndOpen")]
    pub fn allocate(
        &self,
        group: &mut PageGroup,
        num_pages: usize,
        align_pages: usize,
        placement: Placement,
    ) -> Result<(), Error> {
        debug_assert!(group.is_empty());
        if num_pages == 0 {
            return Ok(());
        }
        let memory = self.setup().memory;
        let min_index =
            heap::block_index_with_alignment(align_pages, align_pages).ok_or(svc::OUT_OF_MEMORY)?;
        let mut pool = self.lock(placement.pool);
        self.allocate_group(
            &mut pool,
            group,
            num_pages,
            placement.direction,
            true,
            min_index,
        )?;
        let has_optimized = pool.optimized_process.is_some();
        for block in group.blocks() {
            for (range, start, count) in self.parts(block.start, block.num_pages) {
                let manager = pool.manager(range);
                if has_optimized {
                    manager.set_optimized(memory, start, count, false);
                }
                manager.open(memory, start, count, true);
            }
        }
        Ok(())
    }

    /// Fills an empty group with pages for a process. They have no references yet.
    ///
    /// All bytes have the value `fill`, except in pages that the optimized process
    /// gets back.
    pub fn allocate_for_process(
        &self,
        group: &mut PageGroup,
        num_pages: usize,
        placement: Placement,
        process_id: u64,
        fill: u8,
    ) -> Result<(), Error> {
        debug_assert!(group.is_empty());
        let memory = self.setup().memory;
        let optimized_process = {
            let mut pool = self.lock(placement.pool);
            self.allocate_group(&mut pool, group, num_pages, placement.direction, false, 0)?;
            let optimized_process = pool.optimized_process;
            if optimized_process.is_some_and(|id| id != process_id) {
                for block in group.blocks() {
                    for (range, start, count) in self.parts(block.start, block.num_pages) {
                        pool.manager(range)
                            .set_optimized(memory, start, count, false);
                    }
                }
            }
            optimized_process
        };
        for block in group.blocks() {
            if optimized_process != Some(process_id) {
                memory.fill(block.start, block.size(), fill);
                continue;
            }
            for (range, start, count) in self.parts(block.start, block.num_pages) {
                if fill_new_pages(memory, range, start, count, fill) {
                    self.lock(range.pool)
                        .manager(range)
                        .set_optimized(memory, start, count, true);
                }
            }
        }
        Ok(())
    }

    /// Lets a process keep the content of pages that it frees and gets back.
    #[doc(alias = "InitializeOptimizedMemory")]
    pub fn set_optimized_process(&self, process_id: u64, pool: Pool) -> Result<(), Error> {
        let memory = self.setup().memory;
        let mut pool = self.lock(pool);
        if pool.optimized_process.is_some() {
            return Err(svc::BUSY);
        }
        pool.optimized_process = Some(process_id);
        for manager in pool.managers() {
            let size = optimized_map_size(manager.heap.size());
            memory.fill(manager.optimized_map, size, 0);
        }
        Ok(())
    }

    /// Ends this, if it is still the same process.
    #[doc(alias = "FinalizeOptimizedMemory")]
    pub fn clear_optimized_process(&self, process_id: u64, pool: Pool) {
        self.lock(pool)
            .optimized_process
            .take_if(|id| *id == process_id);
    }

    #[doc(alias = "GetSize")]
    pub fn size(&self) -> usize {
        self.sizes().map(|(_, size)| size).sum()
    }

    #[doc(alias = "GetSize")]
    pub fn pool_size(&self, pool: Pool) -> usize {
        self.sizes()
            .filter(|(of, _)| *of == pool)
            .map(|(_, size)| size)
            .sum()
    }

    fn sizes(&self) -> impl Iterator<Item = (Pool, usize)> {
        let ranges = self.setup().ranges.iter().flatten();
        ranges.map(|range| (range.pool, range.end - range.start))
    }

    #[doc(alias = "GetFreeSize")]
    pub fn free_size(&self) -> usize {
        Pool::ALL.map(|pool| self.pool_free_size(pool)).iter().sum()
    }

    #[doc(alias = "GetFreeSize")]
    pub fn pool_free_size(&self, pool: Pool) -> usize {
        self.lock(pool).num_free_pages() * PAGE_SIZE
    }

    /// Calls `print` with the size and the number of free blocks for each range
    /// and size of blocks.
    #[doc(alias = "DumpFreeList")]
    pub fn for_each_free_block_size(&self, pool: Pool, mut print: impl FnMut(usize, usize)) {
        for manager in self.lock(pool).managers() {
            manager
                .heap
                .free_blocks()
                .for_each(|(size, count)| print(size, count));
        }
    }
}

impl Default for MemoryManager {
    fn default() -> Self {
        Self::new()
    }
}

/// Fills the pages that the optimized process gets for the first time, and returns
/// whether there are any.
#[doc(alias = "ProcessOptimizedAllocation")]
fn fill_new_pages(
    memory: &LinearMap,
    range: &PoolRange,
    start: PhysicalAddress,
    num_pages: usize,
    fill: u8,
) -> bool {
    let mut has_new = false;
    for index in 0..num_pages {
        let page = start + index * PAGE_SIZE;
        let (word, bit) = range.optimized_bit(memory, page);
        if word.load(Relaxed) & bit == 0 {
            memory.fill(page, PAGE_SIZE, fill);
            has_new = true;
        }
    }
    has_new
}

#[cfg(test)]
mod tests {
    use std::vec;
    use std::vec::Vec;

    use ams_kern_base::simulation::Simulation;
    use ams_util::{MIB, TinyMt};

    use super::*;
    use crate::resource::SystemResource;
    use crate::testing;

    fn byte(memory: &LinearMap, address: PhysicalAddress) -> u8 {
        let mut byte = [0];
        memory.read(address, &mut byte);
        byte[0]
    }

    #[test]
    fn pages_are_free_without_references() {
        let _simulation = Simulation::new();
        let manager = testing::memory().manager();
        let total = manager.pool_free_size(Pool::System);
        let pages = manager.allocate_contiguous(3, 1, Pool::System.into());
        let pages = pages.unwrap();
        manager.open(pages + PAGE_SIZE, 1);
        manager.close(pages, 3);
        assert_eq!(manager.pool_free_size(Pool::System), total - PAGE_SIZE);
        manager.close(pages + PAGE_SIZE, 1);
        assert_eq!(manager.pool_free_size(Pool::System), total);
    }

    #[test]
    fn free_pages_cannot_be_opened_or_closed() {
        let _simulation = Simulation::new();
        let manager = testing::memory().manager();
        assert!(testing::panics(|| manager.open(testing::POOL_START, 1)));
        assert!(testing::panics(|| manager.close(testing::POOL_START, 1)));
        assert_eq!(manager.free_size(), manager.size());
    }

    #[test]
    fn the_direction_selects_the_range() {
        let _simulation = Simulation::new();
        let manager = testing::memory().manager();
        let second = testing::POOL_START + 12 * MIB;
        let front = manager.allocate_contiguous(1, 1, Pool::Applet.into());
        assert!(front.unwrap() < testing::POOL_START + 4 * MIB);
        let placement = Placement {
            pool: Pool::Applet,
            direction: Direction::FromBack,
        };
        let back = manager.allocate_contiguous(1, 1, placement).unwrap();
        assert!(second <= back && back < second + 4 * MIB);
        // Too large for either range, but not for a group.
        let num_pages = 6 * MIB / PAGE_SIZE;
        assert_eq!(manager.allocate_contiguous(num_pages, 1, placement), None);
    }

    #[test]
    fn a_failed_allocation_changes_nothing() {
        let _simulation = Simulation::new();
        let memory = testing::memory();
        let manager = memory.manager();
        let resource = SystemResource::System(memory);
        let placement = Placement::from(Pool::System);
        let total = manager.pool_free_size(Pool::System) / PAGE_SIZE;

        let mut group = PageGroup::new(&resource);
        let result = manager.allocate(&mut group, total + 1, 1, placement);
        assert_eq!(result, Err(svc::OUT_OF_MEMORY));
        assert!(group.is_empty());
        assert_eq!(manager.pool_free_size(Pool::System), total * PAGE_SIZE);

        // Leaves only single pages, and too few nodes for all of them.
        let mut pages: Vec<_> =
            core::iter::from_fn(|| manager.allocate_contiguous(1, 1, placement)).collect();
        assert_eq!(pages.len(), total);
        pages.sort();
        for page in pages.iter().step_by(2) {
            manager.close(*page, 1);
        }
        let result = manager.allocate(&mut group, total / 2, 1, placement);
        assert_eq!(result, Err(svc::OUT_OF_RESOURCE));
        assert!(group.is_empty());
        assert_eq!(manager.pool_free_size(Pool::System), total / 2 * PAGE_SIZE);
        assert_eq!(manager.allocate(&mut group, 100, 1, placement), Ok(()));
        assert_eq!(group.num_pages(), 100);
    }

    #[test]
    fn an_optimized_process_keeps_the_content_of_its_pages() {
        let _simulation = Simulation::new();
        let memory = testing::memory();
        let (linear, manager) = (memory.linear(), memory.manager());
        let resource = SystemResource::Application(memory);
        let pool = Pool::SystemNonSecure;
        let total = manager.pool_size(pool) / PAGE_SIZE;
        // Uses the whole pool, so everyone gets the same pages.
        let allocate = |process_id| {
            let mut group = PageGroup::new(&resource);
            manager
                .allocate_for_process(&mut group, total, pool.into(), process_id, b'Z')
                .unwrap();
            let start = group.blocks().next().unwrap().start;
            let old = byte(linear, start);
            linear.write(start, &[process_id as u8]);
            drop(group.open_first());
            old
        };
        assert_eq!(allocate(1), b'Z');
        assert_eq!(allocate(1), b'Z');
        assert_eq!(manager.set_optimized_process(1, pool), Ok(()));
        assert_eq!(manager.set_optimized_process(2, pool), Err(svc::BUSY));
        assert_eq!(allocate(1), b'Z');
        assert_eq!(allocate(1), 1);
        assert_eq!(allocate(2), b'Z');
        assert_eq!(allocate(1), b'Z');
        manager.clear_optimized_process(2, pool);
        assert_eq!(allocate(1), 1);
        manager.clear_optimized_process(1, pool);
        assert_eq!(allocate(1), b'Z');
    }

    #[test]
    fn random_use_matches_a_simple_model() {
        let _simulation = Simulation::new();
        let memory = testing::memory();
        let manager = memory.manager();
        let resource = SystemResource::System(memory);
        let mut random = TinyMt::from_seed(77);
        let mut references = vec![0u16; manager.size() / PAGE_SIZE];
        let mut held: Vec<(PhysicalAddress, usize)> = Vec::new();
        let count = |references: &mut [u16], (start, num_pages), change: i32| {
            let first = (start - testing::POOL_START) / PAGE_SIZE;
            for count in &mut references[first..first + num_pages] {
                assert!(change != 0 || *count == 0, "the page is in use");
                *count = count.strict_add_signed(if change == 0 { 1 } else { change as i16 });
            }
        };
        for _ in 0..3000 {
            let mut below = |end: usize| random.next_u32() as usize % end;
            let pool = Pool::ALL[below(4)];
            match below(5) {
                0 => {
                    let align = 1 << below(6);
                    let num_pages = align * (1 + below(8));
                    let block = manager.allocate_contiguous(num_pages, align, pool.into());
                    let Some(start) = block else { continue };
                    assert!(start.is_aligned(align * PAGE_SIZE));
                    assert_eq!(manager.pool_of(start), pool);
                    count(&mut references, (start, num_pages), 0);
                    held.push((start, num_pages));
                }
                1 => {
                    let mut group = PageGroup::new(&resource);
                    let num_pages = 1 + below(700);
                    if manager
                        .allocate(&mut group, num_pages, 1, pool.into())
                        .is_ok()
                    {
                        assert_eq!(group.num_pages(), num_pages);
                        for block in group.blocks() {
                            let block = (block.start, block.num_pages);
                            count(&mut references, block, 0);
                            held.push(block);
                        }
                    }
                }
                2 if !held.is_empty() => {
                    let (start, num_pages) = held[below(held.len())];
                    let skip = below(num_pages);
                    let part = (start + skip * PAGE_SIZE, 1 + below(num_pages - skip));
                    manager.open(part.0, part.1);
                    count(&mut references, part, 1);
                    held.push(part);
                }
                _ if !held.is_empty() => {
                    let part = held.swap_remove(below(held.len()));
                    manager.close(part.0, part.1);
                    count(&mut references, part, -1);
                }
                _ => {}
            }
            let num_free = references.iter().filter(|count| **count == 0).count();
            assert_eq!(manager.free_size(), num_free * PAGE_SIZE);
        }
        for (start, num_pages) in held {
            manager.close(start, num_pages);
        }
        assert_eq!(manager.free_size(), manager.size());
    }
}
