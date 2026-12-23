// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_kern_core::address::{PAGE_SIZE, PhysicalAddress};

use super::bitmap::Bitmap;
use crate::linear::LinearMap;
use crate::random::BitGenerator;

/// The sizes of blocks as powers of two. The MMU and the one for devices need less
/// memory for them.
const BLOCK_SHIFTS: [u32; 7] = [12, 16, 21, 22, 25, 29, 30];

pub(crate) const NUM_BLOCK_SIZES: usize = BLOCK_SHIFTS.len();

/// Returns the number of pages in a block of a size.
#[doc(alias = "GetBlockNumPages")]
pub const fn pages_per_block(index: usize) -> usize {
    block_size(index) / PAGE_SIZE
}

const fn block_size(index: usize) -> usize {
    1 << BLOCK_SHIFTS[index]
}

/// Returns the alignment of the memory for blocks of a size. They come in groups
/// that can become a larger block.
const fn group_size(index: usize) -> usize {
    if index + 1 < NUM_BLOCK_SIZES {
        block_size(index + 1)
    } else {
        block_size(index)
    }
}

/// Returns the smallest size of blocks that has room for the pages at any place.
#[doc(alias = "GetAlignedBlockIndex")]
pub fn block_index_with_alignment(num_pages: usize, align_pages: usize) -> Option<usize> {
    let pages = num_pages.max(align_pages);
    (0..NUM_BLOCK_SIZES).find(|&index| pages <= pages_per_block(index))
}

/// Returns the largest size of blocks that is not larger than the pages.
#[doc(alias = "GetBlockIndex")]
pub fn block_index(num_pages: usize) -> Option<usize> {
    (0..NUM_BLOCK_SIZES)
        .rev()
        .find(|&index| num_pages >= pages_per_block(index))
}

/// The free blocks of one size.
#[derive(Debug)]
struct Blocks {
    bitmap: Bitmap,
    /// The address of the first bit.
    start: PhysicalAddress,
}

/// The free pages in a range of physical memory.
#[derive(Debug)]
#[doc(alias = "KPageHeap")]
pub struct PageHeap {
    start: PhysicalAddress,
    size: usize,
    blocks: [Blocks; NUM_BLOCK_SIZES],
    random: BitGenerator,
}

impl PageHeap {
    /// Returns the number of bytes that the heap needs for itself.
    #[doc(alias = "CalculateManagementOverheadSize")]
    pub fn storage_size(size: usize) -> usize {
        let size_for = |index: usize| {
            let align = group_size(index);
            let num_bits = (align * 2 + size.next_multiple_of(align)) / block_size(index);
            Bitmap::storage_size(num_bits)
        };
        (0..NUM_BLOCK_SIZES)
            .map(size_for)
            .sum::<usize>()
            .next_multiple_of(PAGE_SIZE)
    }

    /// Creates a heap for a range that has no free pages yet. The storage must be
    /// zero.
    pub fn new(start: PhysicalAddress, size: usize, storage: PhysicalAddress, seed: u32) -> Self {
        debug_assert!(start.is_aligned(PAGE_SIZE) && size.is_multiple_of(PAGE_SIZE));
        let mut next = storage;
        let blocks = core::array::from_fn(|index| {
            let align = group_size(index);
            let first = start.align_down(align);
            let num_bits = ((start + size).align_up(align) - first) / block_size(index);
            let bitmap = Bitmap::new(next, num_bits);
            next += Bitmap::storage_size(num_bits);
            Blocks {
                bitmap,
                start: first,
            }
        });
        assert!(next - storage <= Self::storage_size(size));
        Self {
            start,
            size,
            blocks,
            random: BitGenerator::new(seed),
        }
    }

    pub fn size(&self) -> usize {
        self.size
    }

    fn free_pages_in(&self, index: usize) -> usize {
        self.blocks[index].bitmap.count() * pages_per_block(index)
    }

    pub fn num_free_pages(&self) -> usize {
        (0..NUM_BLOCK_SIZES)
            .map(|index| self.free_pages_in(index))
            .sum()
    }

    /// Returns the number of free blocks for each size of blocks.
    #[doc(alias = "DumpFreeList")]
    pub fn free_blocks(&self) -> impl Iterator<Item = (usize, usize)> {
        (0..NUM_BLOCK_SIZES).map(|index| (block_size(index), self.blocks[index].bitmap.count()))
    }

    fn pop(
        &mut self,
        memory: &LinearMap,
        index: usize,
        is_random: bool,
    ) -> Option<PhysicalAddress> {
        let blocks = &mut self.blocks[index];
        let random = is_random.then_some(&mut self.random);
        let offset = blocks.bitmap.find(memory, random)?;
        blocks.bitmap.clear(memory, offset);
        Some(blocks.start + (offset << BLOCK_SHIFTS[index]))
    }

    /// Takes the first block that is free, or a part of a larger one.
    #[doc(alias = "AllocateByLinearSearch")]
    pub fn allocate_first(&mut self, memory: &LinearMap, index: usize) -> Option<PhysicalAddress> {
        let size = block_size(index);
        for larger in index..NUM_BLOCK_SIZES {
            if let Some(block) = self.pop(memory, larger, false) {
                self.free(
                    memory,
                    block + size,
                    (block_size(larger) - size) / PAGE_SIZE,
                );
                return Some(block);
            }
        }
        None
    }

    /// Takes a random block.
    pub fn allocate_random(&mut self, memory: &LinearMap, index: usize) -> Option<PhysicalAddress> {
        let num_pages = pages_per_block(index);
        self.allocate_at_random(memory, index, num_pages, num_pages)
    }

    /// Takes pages at a random place with an alignment, which is a power of two.
    pub fn allocate_aligned(
        &mut self,
        memory: &LinearMap,
        num_pages: usize,
        align_pages: usize,
    ) -> Option<PhysicalAddress> {
        let index = block_index_with_alignment(num_pages, align_pages)?;
        self.allocate_at_random(memory, index, num_pages, align_pages)
    }

    #[doc(alias = "AllocateByRandom")]
    fn allocate_at_random(
        &mut self,
        memory: &LinearMap,
        index: usize,
        num_pages: usize,
        align_pages: usize,
    ) -> Option<PhysicalAddress> {
        /// With fewer places to choose from, larger blocks are used too.
        const MIN_PLACES: usize = 4;

        let size = num_pages * PAGE_SIZE;
        let align = align_pages * PAGE_SIZE;
        let index = {
            let num_places = |index: usize| {
                (1 + (block_size(index) - size) / align) * self.blocks[index].bitmap.count()
            };
            let mut total = 0;
            let mut end = index;
            while end < NUM_BLOCK_SIZES && total < MIN_PLACES {
                total += num_places(end);
                end += 1;
            }
            if total > 0 && index + 1 < end {
                let mut place = self.random.below(total as u64) as usize;
                (index..end)
                    .find(|&index| match place.checked_sub(num_places(index)) {
                        Some(rest) => {
                            place = rest;
                            false
                        }
                        None => true,
                    })
                    .expect("the place is in one of the blocks")
            } else {
                index
            }
        };

        let block = self.pop(memory, index, true)?;
        let rest = block_size(index) - size;
        let offset = self.random.below(1 + (rest / align) as u64) as usize * align;
        self.free(memory, block, offset / PAGE_SIZE);
        let address = block + offset;
        self.free(memory, address + size, (rest - offset) / PAGE_SIZE);
        Some(address)
    }

    /// Makes pages free. Blocks that are complete then become larger blocks.
    pub fn free(&mut self, memory: &LinearMap, start: PhysicalAddress, num_pages: usize) {
        if num_pages == 0 {
            return;
        }
        let end = start + num_pages * PAGE_SIZE;
        let (largest, middle) = (0..NUM_BLOCK_SIZES)
            .rev()
            .find_map(|index| {
                let size = block_size(index);
                let middle = start.align_up(size)..end.align_down(size);
                (middle.start < middle.end).then_some((index, middle))
            })
            .expect("the range is aligned to pages");

        let mut block = middle.start;
        while block < middle.end {
            self.free_block(memory, block, largest);
            block += block_size(largest);
        }
        let mut before = middle.start;
        let mut after = middle.end;
        for index in (0..largest).rev() {
            let size = block_size(index);
            while before - start >= size {
                before -= size;
                self.free_block(memory, before, index);
            }
            while end - after >= size {
                self.free_block(memory, after, index);
                after += size;
            }
        }
    }

    fn free_block(&mut self, memory: &LinearMap, block: PhysicalAddress, index: usize) {
        let mut block = block;
        for index in index..NUM_BLOCK_SIZES {
            let blocks = &mut self.blocks[index];
            let shift = BLOCK_SHIFTS[index];
            let offset = (block - blocks.start) >> shift;
            blocks.bitmap.set(memory, offset);
            let count = group_size(index) >> shift;
            let first = offset - offset % count;
            if count == 1 || !blocks.bitmap.clear_range(memory, first, count) {
                break;
            }
            block = blocks.start + (first << shift);
        }
    }

    /// Returns the number of the page at an address.
    #[doc(alias = "GetPageOffset")]
    pub fn page_index(&self, address: PhysicalAddress) -> usize {
        (address - self.start) / PAGE_SIZE
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use ams_util::{MIB, TinyMt};

    use super::*;

    const STORAGE: PhysicalAddress = PhysicalAddress::new(0x1000_0000);
    /// Not aligned to anything but pages.
    const START: PhysicalAddress = PhysicalAddress::new(0x8012_3000);
    const NUM_PAGES: usize = 0x2345;

    fn heap() -> (LinearMap, PageHeap) {
        let size = NUM_PAGES * PAGE_SIZE;
        let memory = LinearMap::simulated(STORAGE, PageHeap::storage_size(size));
        let mut heap = PageHeap::new(START, size, STORAGE, 5);
        heap.free(&memory, START, NUM_PAGES);
        (memory, heap)
    }

    #[test]
    fn the_first_block_is_split() {
        let (memory, mut heap) = heap();
        assert_eq!(heap.num_free_pages(), NUM_PAGES);
        let blocks: Vec<_> = heap.free_blocks().collect();
        // One block of 32 MiB at 0x8200_0000 and smaller ones around it.
        assert_eq!(blocks[4], (32 * MIB, 0));
        assert!(blocks[3].1 > 0);
        assert_eq!(heap.allocate_first(&memory, 0), Some(START));
        assert_eq!(heap.allocate_first(&memory, 0), Some(START + PAGE_SIZE));
        let block = heap.allocate_first(&memory, 1).unwrap();
        assert_eq!(block, PhysicalAddress::new(0x8013_0000));
        assert_eq!(heap.num_free_pages(), NUM_PAGES - 2 - 16);
        heap.free(&memory, block, 16);
        heap.free(&memory, START, 2);
        assert_eq!(heap.free_blocks().collect::<Vec<_>>(), blocks);
    }

    #[test]
    fn blocks_never_overlap_and_merge_again() {
        let (memory, mut heap) = heap();
        let blocks: Vec<_> = heap.free_blocks().collect();
        let mut used = std::vec![false; NUM_PAGES];
        let mut parts = Vec::new();
        let mut random = TinyMt::from_seed(8);
        for _ in 0..4000 {
            if random.next_u32().is_multiple_of(3) && !parts.is_empty() {
                let index = random.next_u32() as usize % parts.len();
                let (address, count) = parts.swap_remove(index);
                let first = heap.page_index(address);
                used[first..first + count].fill(false);
                heap.free(&memory, address, count);
            } else {
                let count = 1 + random.next_u32() as usize % 40;
                let align = 1 << (random.next_u32() % 8);
                let Some(address) = heap.allocate_aligned(&memory, count, align) else {
                    continue;
                };
                assert!(address.is_aligned(align * PAGE_SIZE));
                let first = heap.page_index(address);
                assert!(!used[first..first + count].contains(&true));
                used[first..first + count].fill(true);
                parts.push((address, count));
            }
            let num_used = used.iter().filter(|&&is_used| is_used).count();
            assert_eq!(heap.num_free_pages(), NUM_PAGES - num_used);
        }
        for (address, count) in parts {
            heap.free(&memory, address, count);
        }
        assert_eq!(heap.free_blocks().collect::<Vec<_>>(), blocks);
        assert_eq!(heap.allocate_aligned(&memory, NUM_PAGES * 64, 1), None);
    }

    #[test]
    fn sizes_of_blocks_are_found() {
        assert_eq!(block_index(0), None);
        assert_eq!(block_index(15), Some(0));
        assert_eq!(block_index(16), Some(1));
        assert_eq!(block_index(usize::MAX), Some(6));
        assert_eq!(block_index_with_alignment(15, 1), Some(1));
        assert_eq!(block_index_with_alignment(1, 512), Some(2));
        assert_eq!(block_index_with_alignment(0x4_0001, 1), None);
    }
}
