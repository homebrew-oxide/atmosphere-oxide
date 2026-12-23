// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::vec::Vec;
use core::ptr::NonNull;

use ams_results::{Result, fs};

/// The end of a list.
const NONE: u32 = u32::MAX;

#[derive(Clone, Copy, Debug)]
struct List {
    first: u32,
    last: u32,
}

#[derive(Clone, Copy, Debug)]
struct Block {
    /// The order of the free page that begins at this block.
    free_order: Option<u8>,
    previous: u32,
    next: u32,
}

/// A heap of pages. A page of order `n` has `1 << n` blocks and begins at a multiple of its size.
///
/// The heap owns its memory, and a page is a reference that nobody else has. So the owner of a page
/// may also split it and free the parts, as long as each part is a page again.
///
/// Upstream keeps the lists of free pages in the free memory. Here they are next to it, with 12 bytes
/// for each block.
#[derive(Debug)]
#[doc(alias = "FileSystemBuddyHeap")]
pub struct BuddyHeap {
    start: NonNull<u8>,
    block_size: usize,
    blocks: Vec<Block>,
    /// The free pages of every order. The page that was freed first is used first.
    free_lists: Vec<List>,
    free_size: usize,
}

// SAFETY: The heap has the memory for itself, like a mutable slice.
unsafe impl Send for BuddyHeap {}

impl BuddyHeap {
    #[doc(alias = "BufferAlignment")]
    pub const ALIGNMENT: usize = 8;
    #[doc(alias = "BlockSizeMin")]
    pub const MIN_BLOCK_SIZE: usize = 16;
    #[doc(alias = "OrderUpperLimit")]
    pub const ORDER_LIMIT: u32 = 31;

    /// Returns the order of the smallest page that has at least `size` bytes, and at least two blocks.
    #[doc(alias = "QueryOrderMax")]
    pub const fn order_max_for(size: usize, block_size: usize) -> u32 {
        let order = size.div_ceil(block_size).next_power_of_two().ilog2();
        if order == 0 { 1 } else { order }
    }

    /// Creates a heap with pages of up to the order `order_max`. An incomplete block at the end of the
    /// memory is not used.
    ///
    /// # Errors
    ///
    /// [`ALLOCATION_MEMORY_FAILED_IN_FILE_SYSTEM_BUDDY_HEAP_A`](fs::ALLOCATION_MEMORY_FAILED_IN_FILE_SYSTEM_BUDDY_HEAP_A)
    /// if there is no memory for the lists.
    ///
    /// # Panics
    ///
    /// Panics if the memory is not aligned to [`ALIGNMENT`](Self::ALIGNMENT) or smaller than a block,
    /// if the size of a block is not a power of two from [`MIN_BLOCK_SIZE`](Self::MIN_BLOCK_SIZE), or
    /// if `order_max` is zero or not below [`ORDER_LIMIT`](Self::ORDER_LIMIT).
    #[doc(alias = "Initialize")]
    pub fn new(memory: &'static mut [u8], block_size: usize, order_max: u32) -> Result<Self> {
        assert!(memory.as_ptr().addr().is_multiple_of(Self::ALIGNMENT));
        assert!(block_size >= Self::MIN_BLOCK_SIZE && block_size.is_power_of_two());
        assert!(memory.len() >= block_size);
        assert!((1..Self::ORDER_LIMIT).contains(&order_max));
        let block_count = memory.len() / block_size;
        assert!(block_count < NONE as usize, "too many blocks");

        let out_of_memory = fs::ALLOCATION_MEMORY_FAILED_IN_FILE_SYSTEM_BUDDY_HEAP_A;
        let order_count = order_max as usize + 1;
        let mut free_lists = Vec::new();
        let mut blocks = Vec::new();
        if free_lists.try_reserve_exact(order_count).is_err()
            || blocks.try_reserve_exact(block_count).is_err()
        {
            return Err(out_of_memory);
        }
        let empty_list = List {
            first: NONE,
            last: NONE,
        };
        free_lists.resize(order_count, empty_list);
        let used_block = Block {
            free_order: None,
            previous: NONE,
            next: NONE,
        };
        blocks.resize(block_count, used_block);

        let mut heap = Self {
            start: NonNull::from(memory).cast(),
            block_size,
            blocks,
            free_lists,
            free_size: 0,
        };
        let mut block = 0;
        while block < block_count {
            let order = (block_count - block).ilog2().min(order_max);
            heap.push(block, order);
            block += 1 << order;
        }
        Ok(heap)
    }

    #[doc(alias = "GetOrderMax")]
    pub fn order_max(&self) -> u32 {
        self.free_lists.len() as u32 - 1
    }

    #[doc(alias = "GetBlockSize")]
    pub fn block_size(&self) -> usize {
        self.block_size
    }

    #[doc(alias = "GetPageSizeMax")]
    pub fn page_size_max(&self) -> usize {
        self.page_size(self.order_max())
    }

    /// Returns the size of the pages of an order.
    #[doc(alias = "GetBytesFromOrder")]
    pub fn page_size(&self, order: u32) -> usize {
        self.block_size << order
    }

    /// Returns the order of the smallest pages with at least `size` bytes, if there are such pages.
    #[doc(alias = "GetOrderFromBytes")]
    pub fn order_for(&self, size: usize) -> Option<u32> {
        let order = size.div_ceil(self.block_size).checked_next_power_of_two()?;
        Some(order.ilog2()).filter(|&order| order <= self.order_max())
    }

    #[doc(alias = "GetTotalFreeSize")]
    pub fn free_size(&self) -> usize {
        self.free_size
    }

    /// Returns the size of the largest free page, or zero if there is none.
    #[doc(alias = "GetAllocatableSizeMax")]
    pub fn allocatable_size_max(&self) -> usize {
        let order = self.free_lists.iter().rposition(|list| list.first != NONE);
        order.map_or(0, |order| self.page_size(order as u32))
    }

    /// Returns whether an address is in the memory of the heap.
    pub fn contains(&self, address: usize) -> bool {
        let offset = address.wrapping_sub(self.start.addr().get());
        offset < self.blocks.len() * self.block_size
    }

    /// Allocates a page. Its content is what the last owner has left there.
    ///
    /// # Panics
    ///
    /// Panics if the order is larger than [`order_max`](Self::order_max).
    #[doc(alias = "AllocateByOrder")]
    pub fn allocate(&mut self, order: u32) -> Option<&'static mut [u8]> {
        let lists = &self.free_lists[order as usize..];
        let mut page_order = order + lists.iter().position(|list| list.first != NONE)? as u32;
        let block = self.free_lists[page_order as usize].first as usize;
        self.remove(block, page_order);
        while page_order > order {
            page_order -= 1;
            self.push(block + (1 << page_order), page_order);
        }
        let start = self.start.as_ptr().wrapping_add(block * self.block_size);
        // SAFETY: The page was in the free lists, so it is a part of the memory that the heap has for
        // itself, and nobody has a reference to it. It is not in the lists any more.
        Some(unsafe { core::slice::from_raw_parts_mut(start, self.page_size(order)) })
    }

    /// Frees a page or a part of one, which must be a page as well.
    ///
    /// # Panics
    ///
    /// Panics if the page is not from this heap, or if its place and size do not fit to an order.
    #[doc(alias = "Free")]
    pub fn free(&mut self, page: &'static mut [u8]) {
        let address = page.as_ptr().addr();
        assert!(
            !page.is_empty() && self.contains(address),
            "the page is from somewhere else"
        );
        let order = self.order_for(page.len()).expect("the page is too large");
        let offset = address - self.start.addr().get();
        assert!(
            self.page_size(order) == page.len() && offset.is_multiple_of(page.len()),
            "this is not a page"
        );
        self.join(offset / self.block_size, order);
    }

    /// Adds a page to the free pages, together with the free pages next to it.
    #[doc(alias = "JoinBuddies")]
    fn join(&mut self, mut block: usize, mut order: u32) {
        while order < self.order_max() {
            let buddy = block ^ (1 << order);
            let buddy_order = self.blocks.get(buddy).and_then(|buddy| buddy.free_order);
            if buddy_order != Some(order as u8) {
                break;
            }
            self.remove(buddy, order);
            block = block.min(buddy);
            order += 1;
        }
        self.push(block, order);
    }

    #[doc(alias = "PushBack")]
    fn push(&mut self, block: usize, order: u32) {
        let list = &mut self.free_lists[order as usize];
        self.blocks[block] = Block {
            free_order: Some(order as u8),
            previous: list.last,
            next: NONE,
        };
        match list.last {
            NONE => list.first = block as u32,
            last => self.blocks[last as usize].next = block as u32,
        }
        list.last = block as u32;
        self.free_size += self.page_size(order);
    }

    fn remove(&mut self, block: usize, order: u32) {
        let list = &mut self.free_lists[order as usize];
        let Block { previous, next, .. } = self.blocks[block];
        match previous {
            NONE => list.first = next,
            previous => self.blocks[previous as usize].next = next,
        }
        match next {
            NONE => list.last = previous,
            next => self.blocks[next as usize].previous = previous,
        }
        self.blocks[block].free_order = None;
        self.free_size -= self.page_size(order);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffers::tests::leak;
    use std::vec::Vec;

    const BLOCK: usize = 0x100;

    fn heap(size: usize, order_max: u32) -> (BuddyHeap, usize) {
        let memory = leak(size);
        let start = memory.as_ptr().addr();
        (BuddyHeap::new(memory, BLOCK, order_max).unwrap(), start)
    }

    #[test]
    fn a_rest_becomes_smaller_pages() {
        let (heap, _) = heap(BLOCK * 23 + 5, 3);
        assert_eq!(heap.free_size(), BLOCK * 23);
        let orders: Vec<_> = heap.blocks.iter().map(|block| block.free_order).collect();
        assert_eq!(orders[0], Some(3));
        assert_eq!(orders[8], Some(3));
        assert_eq!(orders[16], Some(2));
        assert_eq!(orders[20], Some(1));
        assert_eq!(orders[22], Some(0));
        assert_eq!(orders.iter().flatten().count(), 5);
    }

    #[test]
    fn orders_of_sizes() {
        assert_eq!(BuddyHeap::order_max_for(BLOCK, BLOCK), 1);
        assert_eq!(BuddyHeap::order_max_for(BLOCK * 4, BLOCK), 2);
        assert_eq!(BuddyHeap::order_max_for(BLOCK * 4 + 1, BLOCK), 3);
        let (heap, _) = heap(BLOCK * 8, 3);
        assert_eq!(heap.order_for(0), Some(0));
        assert_eq!(heap.order_for(BLOCK), Some(0));
        assert_eq!(heap.order_for(BLOCK + 1), Some(1));
        assert_eq!(heap.order_for(BLOCK * 8), Some(3));
        assert_eq!(heap.order_for(BLOCK * 8 + 1), None);
        assert_eq!(heap.order_for(usize::MAX), None);
    }

    #[test]
    fn pages_are_divided_and_joined() {
        let (mut heap, start) = heap(BLOCK * 8, 3);
        let page = heap.allocate(0).unwrap();
        assert_eq!(page.as_ptr().addr(), start);
        assert_eq!(heap.free_size(), BLOCK * 7);
        assert_eq!(heap.allocatable_size_max(), BLOCK * 4);
        let second = heap.allocate(0).unwrap();
        assert_eq!(second.as_ptr().addr(), start + BLOCK);
        let third = heap.allocate(1).unwrap();
        assert_eq!(third.as_ptr().addr(), start + BLOCK * 2);
        assert!(heap.allocate(3).is_none());
        heap.free(page);
        heap.free(third);
        assert_eq!(heap.allocatable_size_max(), BLOCK * 4);
        heap.free(second);
        assert_eq!(heap.allocatable_size_max(), BLOCK * 8);
        assert_eq!(heap.free_size(), BLOCK * 8);
    }

    #[test]
    fn parts_of_a_page_can_be_freed() {
        let (mut heap, _) = heap(BLOCK * 8, 3);
        let (head, tail) = heap.allocate(3).unwrap().split_at_mut(BLOCK * 6);
        heap.free(tail);
        assert_eq!(heap.free_size(), BLOCK * 2);
        let (first, second) = head.split_at_mut(BLOCK * 4);
        heap.free(first);
        heap.free(second);
        assert_eq!(heap.allocatable_size_max(), BLOCK * 8);
    }

    #[test]
    #[should_panic(expected = "this is not a page")]
    fn a_page_at_the_wrong_place_is_refused() {
        let (mut heap, _) = heap(BLOCK * 8, 3);
        let page = heap.allocate(3).unwrap();
        heap.free(&mut page[BLOCK..BLOCK * 3]);
    }

    #[test]
    #[should_panic(expected = "somewhere else")]
    fn a_foreign_page_is_refused() {
        let (mut heap, _) = heap(BLOCK * 8, 3);
        heap.free(leak(BLOCK));
    }

    #[test]
    fn random_use_never_overlaps() {
        let (mut heap, start) = heap(BLOCK * 77, 4);
        let mut random = ams_util::TinyMt::from_seed(5);
        let mut pages: Vec<(&'static mut [u8], u8)> = Vec::new();
        for round in 0..20_000_u32 {
            let value = random.next_u32();
            if value & 1 == 0 {
                if let Some(page) = heap.allocate((value >> 1) % 5) {
                    let offset = page.as_ptr().addr() - start;
                    assert!(offset.is_multiple_of(page.len()) && offset + page.len() <= BLOCK * 77);
                    page.fill(round as u8);
                    pages.push((page, round as u8));
                }
            } else if !pages.is_empty() {
                let (page, value) = pages.swap_remove(value as usize / 2 % pages.len());
                assert!(page.iter().all(|&byte| byte == value));
                heap.free(page);
            }
            let used: usize = pages.iter().map(|(page, _)| page.len()).sum();
            assert_eq!(heap.free_size() + used, BLOCK * 77);
        }
        for (page, _) in pages {
            heap.free(page);
        }
        assert_eq!(
            heap.blocks
                .iter()
                .filter(|block| block.free_order.is_some())
                .count(),
            7
        );
    }
}
