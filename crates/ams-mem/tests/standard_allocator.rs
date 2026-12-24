// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Blocks of the standard allocator in real memory.

use core::alloc::{Allocator, GlobalAlloc, Layout};
use core::ptr::NonNull;

use ams_mem::{AllocatorSummary, StandardAllocator};
use ams_os::Mutex;
use ams_os::thread::{ThreadOptions, ThreadStorage, yield_now};
use ams_svc_user::simulation;
use ams_util::TinyMt;

fn heap(size: usize) -> StandardAllocator {
    let heap = StandardAllocator::new();
    heap.initialize(Vec::leak(vec![0; size]));
    heap
}

fn layout(size: usize, align: usize) -> Layout {
    Layout::from_size_align(size, align).unwrap()
}

/// Returns a heap with thread caches. Only the simulation can use it.
fn cached_heap(size: usize) -> &'static StandardAllocator {
    let heap = Box::leak(Box::new(StandardAllocator::new()));
    heap.initialize_with_thread_cache(Vec::leak(vec![0; size]));
    heap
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

/// Allocates, moves and frees blocks, and trades some of them with other threads.
fn work(heap: &'static StandardAllocator, others: &Mutex<Vec<Block>>, seed: u32) {
    let mut generator = TinyMt::from_seed(seed);
    let mut blocks: Vec<Block> = Vec::new();
    for round in 0..4000 {
        let choice = generator.next_u64();
        let limit = [0x40, 0x200, 0xB00, 0x4000][choice as usize / 16 % 4];
        let size = generator.next_u64() as usize % limit + 1;
        let new = layout(size, 1 << (generator.next_u64() % 9));
        let index = generator.next_u64() as usize % blocks.len().max(1);
        match choice % 8 {
            0..4 => {
                if let Some(start) = heap.allocate(new) {
                    blocks.push(Block::new(start, new, round as u8));
                }
            }
            4 | 5 if !blocks.is_empty() => {
                let block = blocks.swap_remove(index);
                block.check(block.layout.size());
                // SAFETY: The block is gone.
                unsafe { heap.free(block.start) };
            }
            6 if !blocks.is_empty() => {
                let block = &mut blocks[index];
                // SAFETY: The old address is only used if the block did not move.
                if let Some(start) = unsafe { heap.reallocate(block.start, new) } {
                    block.start = start;
                    block.check(size.min(block.layout.size()));
                    *block = Block::new(start, new, round as u8);
                }
            }
            7 if !blocks.is_empty() => {
                core::mem::swap(&mut *others.lock(), &mut blocks);
                yield_now();
            }
            _ => {}
        }
    }
    for block in blocks {
        block.check(block.layout.size());
        // SAFETY: The block is gone.
        unsafe { heap.free(block.start) };
    }
}

// SAFETY: A block belongs to whoever has the value.
unsafe impl Send for Block {}

#[test]
fn threads_keep_blocks_for_themselves() {
    static THREADS: [ThreadStorage<0x8000>; 3] = [const { ThreadStorage::new() }; 3];
    static OTHERS: Mutex<Vec<Block>> = Mutex::new(Vec::new());

    simulation::run(|| {
        // The smaller heap runs out of memory all the time.
        for (round, size) in [0x2_0000, 0x40_0000].into_iter().enumerate() {
            let heap = cached_heap(size);
            let everything = heap.total_free_size();
            let threads = [0, 1, 2].map(|index| {
                let seed = (round * 3 + index) as u32;
                let options = ThreadOptions::new("worker", 16);
                let thread = THREADS[index].spawn(&options, move || work(heap, &OTHERS, seed));
                thread.unwrap()
            });
            threads.into_iter().for_each(|thread| thread.join());
            for block in OTHERS.lock().drain(..) {
                block.check(block.layout.size());
                // SAFETY: The block is gone.
                unsafe { heap.free(block.start) };
            }
            // The threads have given back what they kept.
            assert_eq!(heap.total_free_size(), everything);
            assert_eq!(heap.allocatable_size(), everything);
        }
    });
}

#[test]
fn caches_do_not_hide_memory() {
    simulation::run(|| {
        let heap = cached_heap(0x2_0000);
        let everything = heap.total_free_size();
        let small = heap.allocate(layout(0x20, 16)).unwrap();
        let summary = heap.summary();
        assert_eq!((summary.count, summary.size), (1, 0x20));
        // SAFETY: Nothing uses the block.
        unsafe { heap.free(small) };
        assert_eq!(heap.allocate(layout(0x20, 16)), Some(small));
        // SAFETY: As above.
        unsafe { heap.free(small) };
        assert!(heap.total_free_size() < everything);
        heap.clear_thread_cache();
        // Only the cache itself is left.
        assert_eq!(heap.summary(), cached_heap(0x2_0000).summary());
        assert_eq!(everything - heap.total_free_size(), 0x1000);

        // The heap finds room for small blocks until it is full, and then a large one.
        let blocks: Vec<_> = std::iter::from_fn(|| heap.allocate(layout(0x90, 16))).collect();
        assert!(blocks.len() * 0x90 > everything / 10 * 9);
        for block in blocks {
            // SAFETY: Nothing uses the blocks.
            unsafe { heap.free(block) };
        }
        let large = heap.allocate(layout(everything, 16));
        assert_eq!(heap.size_of(large.unwrap().as_ptr()), Some(everything));
    });
}

#[test]
fn caches_can_have_very_many_blocks() {
    simulation::run(|| {
        let heap = cached_heap(0x200_0000);
        let everything = heap.total_free_size();
        let new = || heap.allocate(layout(16, 16)).unwrap();
        for block in Vec::from_iter((0..0x1_8000).map(|_| new())) {
            // SAFETY: Nothing uses the blocks.
            unsafe { heap.free(block) };
        }
        heap.clear_thread_cache();
        assert_eq!(everything - heap.total_free_size(), 0x1000);
    });
}

#[test]
fn summaries_tell_blocks_apart() {
    let heap = heap(0x1_0000);
    assert_eq!(heap.summary().count, 0);
    // The first eight bytes of the hash of an empty message.
    assert_eq!(heap.summary().hash, 0x0D4B_6B5E_EEA3_39DA);
    let first = heap.allocate(layout(0x100, 16)).unwrap();
    let one = heap.summary();
    assert_eq!((one.count, one.size), (1, 0x100));
    let second = heap.allocate(layout(0x100, 16)).unwrap();
    let AllocatorSummary { count, size, hash } = heap.summary();
    assert_eq!((count, size), (2, 0x200));
    assert_ne!(hash, one.hash);
    // SAFETY: Nothing uses the block.
    unsafe { heap.free(first) };
    assert_ne!(heap.summary().hash, one.hash);
    // SAFETY: As above.
    unsafe { heap.free(second) };
    assert_eq!(heap.allocate(layout(0x100, 16)), Some(first));
    assert_eq!(heap.summary(), one);
}

#[test]
fn a_heap_can_give_its_memory_back() {
    simulation::run(|| {
        let heap = cached_heap(0x1_0000);
        let mut vector = Vec::new_in(heap);
        vector.extend(0..1000_u32);
        vector.shrink_to(10);
        assert_eq!(vector.iter().sum::<u32>(), 499_500);
        drop(vector);
        // SAFETY: There are no blocks and no other threads.
        let memory = unsafe { heap.finalize() };
        assert_eq!(memory.len(), 0x1_0000);
        assert_eq!(heap.allocate(layout(1, 1)), None);
        assert!(Allocator::allocate(heap, layout(1, 1)).is_err());

        memory.fill(std::mem::MaybeUninit::new(0));
        // SAFETY: All of it was just set.
        heap.initialize(unsafe { memory.assume_init_mut() });
        assert_eq!(*Box::new_in(7, heap), 7);
        // SAFETY: As above.
        unsafe { heap.finalize() };
        // SAFETY: As above.
        assert!(unsafe { heap.finalize() }.is_empty());
    });
}
