// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The bookkeeping of the heap with blocks of any size.

use core::ops::Range;

use crate::HeapOptions;

/// The record in front of every block.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
#[doc(alias = "ExpHeapMemoryBlockHead")]
pub struct Header {
    magic: u16,
    padding: u16,
    /// The group in the lowest byte, then seven bits of padding before the header, and the
    /// direction.
    attributes: u32,
    size: usize,
    /// The address of the header before this one in the same list, or zero.
    prev: usize,
    next: usize,
}

pub const HEADER_SIZE: usize = size_of::<Header>();
const _: () = assert!(HEADER_SIZE == 0x20);

const FREE_MAGIC: u16 = 0x4652;
const USED_MAGIC: u16 = 0x5544;

pub const MIN_ALIGNMENT: usize = 4;
const MIN_BLOCK_SIZE: usize = 4;
/// The smallest free region that can have a header.
pub const MIN_REGION_SIZE: usize = HEADER_SIZE + MIN_BLOCK_SIZE;
/// Unused bytes before or after a new block become a free block from this size on.
#[doc(alias = "MaximumPaddingalignment")]
const MAX_PADDING: usize = 0x80;

/// Which free block a new one goes to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AllocationMode {
    /// The first one that is large enough.
    #[default]
    #[doc(alias = "AllocationMode_FirstFit")]
    FirstFit,
    /// The smallest one that is large enough.
    #[doc(alias = "AllocationMode_BestFit")]
    BestFit,
}

/// The end of the heap at which the search for a free block begins.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[doc(alias = "AllocationDirection")]
pub enum Direction {
    #[default]
    #[doc(alias = "AllocationDirection_Front")]
    Front,
    /// For blocks that live for a short time, so that they do not split the free memory.
    #[doc(alias = "AllocationDirection_Back")]
    Back,
}

/// The record of a block in use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockInfo {
    /// The size, which can be a bit larger than requested.
    #[doc(alias = "GetExpHeapMemoryBlockSize")]
    pub size: usize,
    /// The group of the heap at the time of the allocation.
    #[doc(alias = "GetExpHeapMemoryBlockGroupId")]
    pub group: u8,
    #[doc(alias = "GetExpHeapMemoryBlockAllocationDirection")]
    pub direction: Direction,
}

impl Header {
    fn new(magic: u16, region: &Range<usize>) -> Self {
        Self {
            magic,
            size: region.len() - HEADER_SIZE,
            ..Self::default()
        }
    }

    fn end(&self, address: usize) -> usize {
        address + HEADER_SIZE + self.size
    }

    /// Returns the region that belongs to the block, with the bytes before the header.
    #[doc(alias = "GetMemoryBlockRegion")]
    fn region(&self, address: usize) -> Range<usize> {
        let padding = (self.attributes >> 8) & 0x7F;
        address - padding as usize..self.end(address)
    }

    fn info(&self) -> BlockInfo {
        BlockInfo {
            size: self.size,
            group: self.attributes as u8,
            direction: match self.attributes >> 15 & 1 {
                0 => Direction::Front,
                _ => Direction::Back,
            },
        }
    }
}

/// The memory of a heap.
pub trait Store {
    /// Returns the header that was stored at an address.
    fn load(&self, address: usize) -> Header;
    fn store(&mut self, address: usize, header: Header);
    /// Fills memory that no block uses.
    fn fill(&mut self, region: Range<usize>, pattern: u32);
}

/// Headers that refer to each other, with their first and last address. Zero stands for none.
#[derive(Clone, Copy, Debug, Default)]
struct List {
    first: usize,
    last: usize,
}

impl List {
    /// Adds a header before `next`, or at the end if that is zero.
    fn insert(&mut self, store: &mut impl Store, next: usize, address: usize, mut header: Header) {
        header.next = next;
        header.prev = match next {
            0 => self.last,
            next => store.load(next).prev,
        };
        store.store(address, header);
        self.connect(store, header.prev, address);
        self.connect(store, address, next);
    }

    /// Removes a header and returns the address of the one behind it.
    fn remove(&mut self, store: &mut impl Store, address: usize) -> usize {
        let Header { prev, next, .. } = store.load(address);
        self.connect(store, prev, next);
        next
    }

    fn connect(&mut self, store: &mut impl Store, prev: usize, next: usize) {
        match prev {
            0 => self.first = next,
            _ => {
                let header = store.load(prev);
                store.store(prev, Header { next, ..header });
            }
        }
        match next {
            0 => self.last = prev,
            _ => {
                let header = store.load(next);
                store.store(next, Header { prev, ..header });
            }
        }
    }

    fn iter<S: Store>(self, store: &S) -> impl Iterator<Item = (usize, Header)> {
        walk(store, self.first, |header| header.next)
    }

    fn iter_back<S: Store>(self, store: &S) -> impl Iterator<Item = (usize, Header)> {
        walk(store, self.last, |header| header.prev)
    }
}

fn walk<S: Store>(
    store: &S,
    first: usize,
    next: impl Fn(&Header) -> usize,
) -> impl Iterator<Item = (usize, Header)> {
    let get = move |address| (address != 0).then(|| (address, store.load(address)));
    core::iter::successors(get(first), move |(_, header)| get(next(header)))
}

/// The blocks in a region of memory. Free blocks are in the order of their addresses, and never next
/// to each other.
#[derive(Debug)]
#[doc(alias = "ExpHeapHead")]
pub struct Blocks<S> {
    pub store: S,
    pub region: Range<usize>,
    free: List,
    used: List,
    pub options: HeapOptions,
    pub mode: AllocationMode,
    pub group: u8,
    pub use_margins: bool,
}

impl<S: Store> Blocks<S> {
    /// Creates the bookkeeping for a region that is not in use.
    pub const fn new(store: S, region: Range<usize>, options: HeapOptions) -> Self {
        Self {
            store,
            region,
            free: List { first: 0, last: 0 },
            used: List { first: 0, last: 0 },
            options,
            mode: AllocationMode::FirstFit,
            group: 0,
            use_margins: false,
        }
    }

    /// Makes the region one free block, which must be large enough for it.
    #[doc(alias = "InitializeExpHeap")]
    pub fn init(&mut self) {
        let region = self.region.clone();
        self.fill(region.clone(), self.options.unallocated());
        self.insert_free(0, region);
    }

    fn fill(&mut self, region: Range<usize>, pattern: Option<u32>) {
        if let Some(pattern) = pattern
            && !region.is_empty()
        {
            self.store.fill(region, pattern);
        }
    }

    #[doc(alias = "InitializeFreeMemoryBlock")]
    fn insert_free(&mut self, next: usize, region: Range<usize>) {
        let header = Header::new(FREE_MAGIC, &region);
        self.free
            .insert(&mut self.store, next, region.start, header);
    }

    /// Returns the address of a new block. The size must not be zero.
    #[doc(alias = "AllocateFromHead")]
    #[doc(alias = "AllocateFromTail")]
    pub fn allocate(&mut self, size: usize, align: usize, direction: Direction) -> Option<usize> {
        let size = size.checked_next_multiple_of(MIN_ALIGNMENT)?;
        let align = align.max(MIN_ALIGNMENT);
        let (free, block) = match direction {
            Direction::Front => self.find(self.free.iter(&self.store), size, align),
            Direction::Back => self.find(self.free.iter_back(&self.store), size, align),
        }?;
        self.use_free_block(free, block, size, direction);
        Some(block)
    }

    /// Returns the address of a free block and of the memory in it that suits the new one.
    fn find(
        &self,
        free: impl Iterator<Item = (usize, Header)>,
        size: usize,
        align: usize,
    ) -> Option<(usize, usize)> {
        let mut fitting = free.filter_map(|(address, header)| {
            let block = (address + HEADER_SIZE).checked_next_multiple_of(align)?;
            (block.checked_add(size)? <= header.end(address)).then_some((address, block, header))
        });
        let (address, block, _) = match self.mode {
            AllocationMode::FirstFit => fitting.next(),
            AllocationMode::BestFit => fitting.min_by_key(|(.., header)| header.size),
        }?;
        Some((address, block))
    }

    #[doc(alias = "ConvertFreeBlockToUsedBlock")]
    fn use_free_block(&mut self, free: usize, block: usize, size: usize, direction: Direction) {
        let old = free..self.store.load(free).end(free);
        let mut front = old.start..block - HEADER_SIZE;
        let mut back = block + size..old.end;
        let next = self.free.remove(&mut self.store, free);

        let is_worth_it = |region: &Range<usize>, is_margin: bool| {
            let is_small = is_margin && !self.use_margins && region.len() < MAX_PADDING;
            region.len() >= MIN_REGION_SIZE && !is_small
        };
        let keep_front = is_worth_it(&front, direction == Direction::Front);
        let keep_back = is_worth_it(&back, direction == Direction::Back);
        if keep_front {
            self.insert_free(next, front.clone());
        } else {
            front.end = front.start;
        }
        if keep_back {
            self.insert_free(next, back.clone());
        } else {
            back.start = back.end;
        }

        let used = block - HEADER_SIZE..back.start;
        self.fill(front.end..used.end, self.options.allocated());
        let padding = (used.start - front.end) as u32;
        let header = Header {
            attributes: u32::from(self.group) | padding << 8 | (direction as u32) << 15,
            ..Header::new(USED_MAGIC, &used)
        };
        self.used.insert(&mut self.store, 0, used.start, header);
    }

    /// Returns the header of a block in use.
    ///
    /// # Panics
    ///
    /// Panics if there is no such block, as far as its header tells.
    #[doc(alias = "IsValidUsedMemoryBlock")]
    fn used_header(&self, block: usize) -> (usize, Header) {
        let is_inside = self.region.start + HEADER_SIZE <= block && block < self.region.end;
        assert!(is_inside, "the block is not in this heap");
        let address = block - HEADER_SIZE;
        let header = self.store.load(address);
        let is_used = header.magic == USED_MAGIC && header.size <= self.region.end - block;
        assert!(is_used, "the block is not in use");
        (address, header)
    }

    pub fn info(&self, block: usize) -> BlockInfo {
        self.used_header(block).1.info()
    }

    /// Frees a block.
    #[doc(alias = "FreeToExpHeap")]
    pub fn free(&mut self, block: usize) {
        let (address, header) = self.used_header(block);
        self.used.remove(&mut self.store, address);
        // The region was large enough for a header before, so it still is.
        self.free_region(header.region(address));
    }

    /// Makes a region a free block, together with the free blocks next to it. Returns false if it
    /// is too small.
    #[doc(alias = "CoalesceFreedRegion")]
    fn free_region(&mut self, mut region: Range<usize>) -> bool {
        let next = self
            .free
            .iter(&self.store)
            .find(|&(address, _)| address >= region.start);
        let prev = match next {
            Some((_, header)) => header.prev,
            None => self.free.last,
        };
        let mut insert_before = next.map_or(0, |(address, _)| address);
        if let Some((address, header)) = next
            && address == region.end
        {
            region.end = header.end(address);
            insert_before = self.free.remove(&mut self.store, address);
            self.fill(address..address + HEADER_SIZE, self.options.unallocated());
        }
        if prev != 0 && self.store.load(prev).end(prev) == region.start {
            region.start = prev;
            self.free.remove(&mut self.store, prev);
        }
        if region.len() < MIN_REGION_SIZE {
            return false;
        }
        self.fill(region.clone(), self.options.freed());
        self.insert_free(insert_before, region);
        true
    }

    /// Changes the size of a block without moving it. Returns the new size, or `None` if there is
    /// no room to grow. A block that cannot get smaller keeps its size.
    #[doc(alias = "ResizeExpHeapMemoryBlock")]
    pub fn resize(&mut self, block: usize, size: usize) -> Option<usize> {
        let (address, header) = self.used_header(block);
        let size = size.checked_next_multiple_of(MIN_ALIGNMENT)?;
        if size < header.size {
            self.store.store(address, Header { size, ..header });
            if !self.free_region(block + size..block + header.size) {
                self.store.store(address, header);
                return Some(header.size);
            }
            return Some(size);
        }
        if size == header.size {
            return Some(size);
        }

        let old_end = block + header.size;
        let new_end = block.checked_add(size)?;
        let (_, next) = self
            .free
            .iter(&self.store)
            .find(|&(address, _)| address == old_end)?;
        let mut rest = new_end..next.end(old_end);
        if rest.start > rest.end {
            return None;
        }
        let insert_before = self.free.remove(&mut self.store, old_end);
        if rest.len() >= MIN_REGION_SIZE {
            self.insert_free(insert_before, rest.clone());
        } else {
            rest.start = rest.end;
        }
        let size = rest.start - block;
        self.store.store(address, Header { size, ..header });
        self.fill(old_end..rest.start, self.options.allocated());
        Some(size)
    }

    /// Takes the free memory at the end out of the heap.
    #[doc(alias = "AdjustExpHeap")]
    pub fn take_end(&mut self) -> Option<Range<usize>> {
        let last = self.free.last;
        if last == 0 || self.store.load(last).end(last) != self.region.end {
            return None;
        }
        self.free.remove(&mut self.store, last);
        let taken = last..self.region.end;
        self.region.end = last;
        Some(taken)
    }

    /// Returns the size of all free blocks together.
    #[doc(alias = "GetExpHeapTotalFreeSize")]
    pub fn total_free_size(&self) -> usize {
        self.free
            .iter(&self.store)
            .map(|(_, header)| header.size)
            .sum()
    }

    /// Returns the size of the largest block that can be allocated.
    #[doc(alias = "GetExpHeapAllocatableSize")]
    pub fn allocatable_size(&self, align: usize) -> usize {
        self.free
            .iter(&self.store)
            .filter_map(|(address, header)| {
                let block = (address + HEADER_SIZE).checked_next_multiple_of(align)?;
                header.end(address).checked_sub(block)
            })
            .max()
            .unwrap_or(0)
    }

    /// Returns the addresses of the blocks in use, in the order of their allocation.
    #[doc(alias = "VisitExpHeapAllocatedBlocks")]
    pub fn used(&self) -> impl Iterator<Item = (usize, BlockInfo)> {
        self.used
            .iter(&self.store)
            .map(|(address, header)| (address + HEADER_SIZE, header.info()))
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use ams_util::TinyMt;
    use std::collections::BTreeMap;
    use std::vec::Vec;

    /// Memory that knows which addresses hold a header.
    #[derive(Default)]
    struct Model(BTreeMap<usize, Header>);

    impl Store for Model {
        fn load(&self, address: usize) -> Header {
            self.0[&address]
        }

        fn store(&mut self, address: usize, header: Header) {
            assert_eq!(address % MIN_ALIGNMENT, 0);
            let others = address + 1 - HEADER_SIZE..address + HEADER_SIZE;
            let overlapping: Vec<_> = self.0.range(others).map(|(&at, _)| at).collect();
            for old in overlapping {
                self.0.remove(&old);
            }
            self.0.insert(address, header);
        }

        fn fill(&mut self, region: Range<usize>, _pattern: u32) {
            assert_eq!(region.start % 4 + region.len() % 4, 0);
        }
    }

    fn heap(size: usize) -> Blocks<Model> {
        let mut blocks = Blocks::new(
            Model::default(),
            0x1000..0x1000 + size,
            HeapOptions::default(),
        );
        blocks.init();
        blocks
    }

    /// Checks that the blocks cover the region without a gap or an overlap.
    fn check(heap: &Blocks<Model>) {
        let free = heap.free.iter(&heap.store).map(|(address, header)| {
            assert_eq!(header.magic, FREE_MAGIC);
            (address..header.end(address), true)
        });
        let used = heap.used.iter(&heap.store).map(|(address, header)| {
            assert_eq!(header.magic, USED_MAGIC);
            (header.region(address), false)
        });
        let free: Vec<_> = free.collect();
        assert!(free.is_sorted_by_key(|(region, _)| region.start));
        let mut all: Vec<_> = free.into_iter().chain(used).collect();
        all.sort_by_key(|(region, _)| region.start);
        let mut end = heap.region.start;
        let mut last_was_free = false;
        for (region, is_free) in all {
            assert_eq!(region.start, end);
            assert!(!(is_free && last_was_free), "free blocks side by side");
            last_was_free = is_free;
            end = region.end;
        }
        assert_eq!(end, heap.region.end);
    }

    #[test]
    fn random_operations_keep_the_heap_whole() {
        for seed in 0..40 {
            let mut random = TinyMt::from_seed(seed);
            let mut heap = heap(0x4000);
            let whole = heap.total_free_size();
            if seed % 2 == 1 {
                heap.mode = AllocationMode::BestFit;
            }
            heap.use_margins = seed % 4 >= 2;
            let mut blocks: Vec<(usize, usize)> = Vec::new();
            for _ in 0..400 {
                let number = random.next_u32() as usize;
                match number % 8 {
                    0..=3 => {
                        let size = number / 8 % 0x300 + 1;
                        let align = 1 << (number / 0x10000 % 9);
                        let direction = match number / 0x100_0000 % 2 {
                            0 => Direction::Front,
                            _ => Direction::Back,
                        };
                        let fits = heap.allocatable_size(align) >= size.next_multiple_of(4);
                        let block = heap.allocate(size, align, direction);
                        assert_eq!(block.is_some(), fits);
                        if let Some(block) = block {
                            assert_eq!(block % align, 0);
                            let info = heap.info(block);
                            assert!(info.size >= size && info.direction == direction);
                            blocks.push((block, info.size));
                        }
                    }
                    4..=6 if !blocks.is_empty() => {
                        let (block, size) = blocks.swap_remove(number / 8 % blocks.len());
                        assert_eq!(heap.info(block).size, size);
                        heap.free(block);
                    }
                    7 if !blocks.is_empty() => {
                        let index = number / 8 % blocks.len();
                        let (block, old) = blocks[index];
                        let wanted = number / 0x10000 % 0x300 + 1;
                        match heap.resize(block, wanted) {
                            Some(size) => {
                                assert!(size >= wanted);
                                blocks[index].1 = size;
                            }
                            None => assert!(wanted > old),
                        }
                        assert_eq!(heap.info(block).size, blocks[index].1);
                    }
                    _ => {}
                }
                check(&heap);
                assert_eq!(heap.used().count(), blocks.len());
            }
            for (block, _) in blocks {
                heap.free(block);
            }
            check(&heap);
            assert_eq!(heap.total_free_size(), whole);
        }
    }

    #[test]
    fn front_and_back_grow_towards_each_other() {
        let mut heap = heap(0x1000);
        let front = heap.allocate(0x100, 0x10, Direction::Front).unwrap();
        let back = heap.allocate(0x100, 0x10, Direction::Back).unwrap();
        assert_eq!(front, 0x1020);
        // The search starts at the back, but a free block is used from its start.
        assert_eq!(back, 0x1140);
        heap.free(front);
        assert_eq!(heap.allocate(0x40, 4, Direction::Back), Some(0x1260));
        assert_eq!(heap.allocate(0x40, 4, Direction::Front), Some(0x1020));
        check(&heap);
    }

    #[test]
    fn best_fit_takes_the_smallest_hole() {
        let mut heap = heap(0x2000);
        let blocks = [0x200, 0x10, 0x80, 0x10, 0x100, 0x10]
            .map(|size| heap.allocate(size, 4, Direction::Front).unwrap());
        for index in [0, 2, 4] {
            heap.free(blocks[index]);
        }
        heap.mode = AllocationMode::BestFit;
        assert_eq!(heap.allocate(0x70, 4, Direction::Front), Some(blocks[2]));
        heap.mode = AllocationMode::FirstFit;
        assert_eq!(heap.allocate(0x70, 4, Direction::Front), Some(blocks[0]));
        check(&heap);
    }

    #[test]
    fn end_can_leave_the_heap() {
        let mut heap = heap(0x1000);
        let block = heap.allocate(0x100, 4, Direction::Front).unwrap();
        assert_eq!(heap.take_end(), Some(block + 0x100..0x2000));
        assert_eq!(heap.take_end(), None);
        assert_eq!(heap.allocate(4, 4, Direction::Front), None);
        check(&heap);
        heap.free(block);
        check(&heap);
    }

    #[test]
    #[should_panic(expected = "the block is not in use")]
    fn double_free_is_noticed() {
        let mut heap = heap(0x1000);
        let block = heap.allocate(0x100, 4, Direction::Front).unwrap();
        heap.free(block);
        heap.free(block);
    }

    #[test]
    #[should_panic(expected = "the block is not in this heap")]
    fn foreign_block_is_noticed() {
        heap(0x1000).free(0x4000);
    }
}
