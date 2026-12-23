// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Blocks of the standard allocator in real memory.

use core::alloc::{GlobalAlloc, Layout};
use core::ptr::NonNull;

use ams_mem::StandardAllocator;
use ams_util::TinyMt;

fn heap(size: usize) -> StandardAllocator {
    let heap = StandardAllocator::new();
    heap.initialize(Vec::leak(vec![0; size]));
    heap
}

fn layout(size: usize, align: usize) -> Layout {
    Layout::from_size_align(size, align).unwrap()
}

/// A block that is filled with a number.
struct Block {
    start: NonNull<u8>,
    layout: Layout,
    mark: u8,
}

impl Block {
    fn new(start: NonNull<u8>, layout: Layout, mark: u8) -> Self {
        assert_eq!(start.addr().get() % layout.align(), 0);
        // SAFETY: The block has that size and no other user.
        unsafe { start.write_bytes(mark, layout.size()) };
        Self {
            start,
            layout,
            mark,
        }
    }

    fn check(&self, size: usize) {
        // SAFETY: The block has at least that size, and `new` has filled it.
        let contents = unsafe { NonNull::slice_from_raw_parts(self.start, size).as_ref() };
        assert!(contents.iter().all(|byte| *byte == self.mark));
    }
}

#[test]
fn blocks_keep_their_contents() {
    let heap = heap(0x10_0000);
    let everything = heap.total_free_size();
    assert_eq!(heap.allocatable_size(), everything);
    let mut generator = TinyMt::from_seed(5);
    let mut blocks: Vec<Block> = Vec::new();
    let mut failures = 0;
    for round in 0..20_000 {
        let choice = generator.next_u64();
        let limit = [0x100, 0x1000, 0x8000][choice as usize / 16 % 3];
        let size = generator.next_u64() as usize % limit + 1;
        let new = layout(size, 1 << (generator.next_u64() % 14));
        let index = generator.next_u64() as usize % blocks.len().max(1);
        match choice % 4 {
            0 | 1 => match heap.allocate(new) {
                Some(start) => blocks.push(Block::new(start, new, round as u8)),
                None => failures += 1,
            },
            2 if !blocks.is_empty() => {
                let block = blocks.swap_remove(index);
                block.check(block.layout.size());
                assert!(heap.size_of(block.start.as_ptr()) >= Some(block.layout.size()));
                // SAFETY: The block is gone.
                unsafe { heap.free(block.start) };
            }
            3 if !blocks.is_empty() => {
                let block = &mut blocks[index];
                // SAFETY: The old address is only used if the block did not move.
                match unsafe { heap.reallocate(block.start, new) } {
                    Some(start) => {
                        block.start = start;
                        block.check(size.min(block.layout.size()));
                        *block = Block::new(start, new, round as u8);
                    }
                    None => {
                        failures += 1;
                        block.check(block.layout.size());
                    }
                }
            }
            _ => {}
        }
    }
    assert!(failures > 0, "the test never ran out of memory");

    let mut found = Vec::new();
    heap.for_each_block(|start, size| found.push((start, size)));
    blocks.sort_by_key(|block| block.start);
    assert!(
        blocks
            .iter()
            .map(|block| block.start)
            .eq(found.iter().map(|(start, _)| *start))
    );
    for block in blocks {
        block.check(block.layout.size());
        // SAFETY: The block is gone.
        unsafe { heap.free(block.start) };
    }
    assert_eq!(heap.total_free_size(), everything);
}

#[test]
fn large_blocks_change_in_place() {
    let heap = heap(0x2_0000);
    let first = heap.allocate(layout(0x4000, 16)).unwrap();
    let second = heap.allocate(layout(0x1000, 16)).unwrap();
    // SAFETY: Nothing uses the end of the block.
    assert_eq!(unsafe { heap.shrink(first, 0x1001) }, 0x2000);
    assert_eq!(
        heap.allocate(layout(0x2000, 16)),
        NonNull::new(first.as_ptr().wrapping_add(0x2000))
    );

    // SAFETY: As above.
    let grown = unsafe { heap.reallocate(second, layout(0x8000, 16)) };
    assert_eq!(
        (grown, heap.size_of(second.as_ptr())),
        (Some(second), Some(0x8000))
    );
    // SAFETY: Nothing uses the old address if the block moves.
    let moved = unsafe { heap.reallocate(first, layout(0x3000, 16)) }.unwrap();
    assert_ne!(moved, first);
    assert_eq!(heap.size_of(first.as_ptr()), None);
    assert_eq!(heap.size_of(moved.as_ptr().wrapping_add(16)), None);
}

#[test]
fn a_heap_without_memory_has_no_room() {
    let heap = StandardAllocator::new();
    assert_eq!(heap.allocate(layout(1, 1)), None);
    // SAFETY: The layout is not empty.
    assert!(unsafe { heap.alloc(layout(1, 1)) }.is_null());
    assert_eq!(heap.total_free_size(), 0);
    heap.initialize(Vec::leak(vec![0; StandardAllocator::MIN_SIZE]));
    assert!(heap.allocatable_size() >= 0x2000);
    assert!(heap.allocate(layout(1, 1)).is_some());
}

#[test]
#[should_panic(expected = "is not a block of this heap")]
fn notices_a_second_free() {
    let heap = heap(0x1_0000);
    let block = heap.allocate(layout(100, 16)).unwrap();
    // SAFETY: Nothing uses the block.
    unsafe { heap.free(block) };
    // SAFETY: As above. This one panics.
    unsafe { heap.free(block) };
}
