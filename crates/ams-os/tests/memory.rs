// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Memory from the kernel, one kind per test. The heap is one per process, so only one test may use it.

mod common;

use ams_os::memory::{MEMORY_BLOCK_UNIT_SIZE, VirtualAddressMemory, versioned_size};
use ams_os::{
    MEMORY_PAGE_SIZE, MemoryBlock, SharedMemory, TransferMemory, memory_heap_size,
    set_memory_heap_size, set_memory_permission, set_memory_uncached,
};
use ams_results::os;
use ams_svc_user::simulation::run;
use ams_svc_user::{MemoryAttribute, MemoryPermission, MemoryState, query_memory};
use ams_util::TinyMt;

const UNIT: usize = MEMORY_BLOCK_UNIT_SIZE;
const READ_WRITE: MemoryPermission = MemoryPermission::READ_WRITE;

fn address(block: &[u8]) -> usize {
    block.as_ptr().addr()
}

#[test]
fn the_heap_gives_out_the_best_fit() {
    run(|| {
        assert_eq!(MemoryBlock::from_heap(UNIT).unwrap_err(), os::OUT_OF_MEMORY);
        set_memory_heap_size(8 * UNIT).unwrap();
        let blocks = [1, 2, 1, 1, 3].map(|units| MemoryBlock::from_heap(units * UNIT).unwrap());
        assert_eq!(MemoryBlock::from_heap(UNIT).unwrap_err(), os::OUT_OF_MEMORY);
        let start = address(&blocks[0]);
        let offsets = blocks
            .each_ref()
            .map(|block| (address(block) - start) / UNIT);
        assert_eq!(offsets, [0, 1, 3, 4, 5]);

        // The gap of one unit fits better than the one of two.
        let [first, second, third, fourth, last] = blocks;
        drop((second, fourth));
        let small = MemoryBlock::from_heap(UNIT).unwrap();
        assert_eq!(address(&small), start + 4 * UNIT);
        // Neighbors become one gap again, whatever the order.
        drop(small);
        drop(first);
        drop(third);
        let large = MemoryBlock::from_heap(5 * UNIT).unwrap();
        assert_eq!(address(&large), start);

        assert_eq!(set_memory_heap_size(6 * UNIT), Err(os::BUSY));
        drop(large);
        // The free block at the start does not help.
        assert_eq!(set_memory_heap_size(4 * UNIT), Err(os::BUSY));
        drop(last);
        set_memory_heap_size(3 * UNIT).unwrap();
        assert_eq!(memory_heap_size(), 3 * UNIT);
        set_memory_heap_size(4 * UNIT).unwrap();
        // The next user gets a block with the default access.
        let block = MemoryBlock::from_heap(4 * UNIT).unwrap();
        let part = &raw const block[UNIT..UNIT + 0x1000];
        // SAFETY: Nothing uses the memory.
        unsafe { set_memory_permission(part.cast_mut(), MemoryPermission::NONE) };
        // SAFETY: As above.
        unsafe { set_memory_uncached(part.cast_mut(), true) };
        let (info, _) = query_memory(address(&block) + UNIT).unwrap();
        assert_eq!(
            (info.size, info.permission),
            (0x1000, MemoryPermission::NONE)
        );
        assert_eq!(info.attribute, MemoryAttribute::UNCACHED);
        drop(block);
        let (info, _) = query_memory(start).unwrap();
        assert_eq!(
            (info.size as usize, info.permission),
            (4 * UNIT, READ_WRITE)
        );
        assert_eq!(info.attribute, MemoryAttribute::empty());

        random_blocks(start);
        set_memory_heap_size(0).unwrap();
        assert_eq!(MemoryBlock::from_heap(UNIT).unwrap_err(), os::OUT_OF_MEMORY);
    });
}

/// Fills blocks with a number and checks that nobody else changes it.
fn random_blocks(start: usize) {
    const UNITS: usize = 16;
    set_memory_heap_size(UNITS * UNIT).unwrap();
    let mut generator = TinyMt::from_seed(4);
    let mut blocks: Vec<(MemoryBlock, u8)> = Vec::new();
    for round in 0..300 {
        let random = generator.next_u64() as usize;
        if random % 2 == 0 && !blocks.is_empty() {
            let (block, mark) = blocks.swap_remove(random / 2 % blocks.len());
            assert_eq!([block[0], block[block.len() - 1]], [mark; 2]);
            continue;
        }
        let size = (random / 2 % 6 + 1) * UNIT;
        match MemoryBlock::from_heap(size) {
            Ok(mut block) => {
                let offset = address(&block) - start;
                assert!(offset.is_multiple_of(UNIT) && offset + size <= UNITS * UNIT);
                let mark = round as u8;
                let last = block.len() - 1;
                (block[0], block[last]) = (mark, mark);
                blocks.push((block, mark));
            }
            Err(error) => {
                assert_eq!(error, os::OUT_OF_MEMORY);
                let mut used: Vec<_> = blocks
                    .iter()
                    .map(|(block, _)| block.as_ptr_range())
                    .collect();
                used.sort_by_key(|range| range.start);
                let mut end = start;
                for range in used {
                    assert!(range.start.addr() - end < size);
                    end = range.end.addr();
                }
                assert!(start + UNITS * UNIT - end < size);
            }
        }
    }
    drop(blocks);
    assert_eq!(
        MemoryBlock::from_heap(UNITS * UNIT).unwrap().len(),
        UNITS * UNIT
    );
}

#[test]
fn pools_map_memory_with_guard_pages() {
    run(|| {
        let mut blocks = [
            MemoryBlock::from_insecure_pool(0x4000).unwrap(),
            MemoryBlock::from_unsafe_pool(0x3000).unwrap(),
        ];
        let states = [MemoryState::INSECURE, MemoryState::NORMAL];
        for (block, state) in blocks.iter_mut().zip(states) {
            block.fill(0x5A);
            let start = address(block);
            let (info, _) = query_memory(start).unwrap();
            assert_eq!(info.state, state);
            assert_eq!(
                (info.base_address, info.size),
                (start as u64, block.len() as u64)
            );
            for neighbor in [start - 4 * MEMORY_PAGE_SIZE, start + block.len()] {
                assert_eq!(query_memory(neighbor).unwrap().0.state, MemoryState::FREE);
            }
        }
        let start = address(&blocks[0]);
        drop(blocks);
        assert_eq!(query_memory(start).unwrap().0.state, MemoryState::FREE);
    });
}

#[test]
fn shared_memory_has_the_same_contents_for_everybody() {
    run(|| {
        let mut memory = SharedMemory::create(0x4000, READ_WRITE, MemoryPermission::READ).unwrap();
        let first = memory.map(READ_WRITE).unwrap();
        assert_eq!(memory.memory(), Some(first));
        // SAFETY: The memory is mapped and has no other user.
        unsafe { first.cast::<u32>().write_volatile(1234) };

        // The mapping of the other side ends with its object, the memory does not.
        let mut other = SharedMemory::from_handle(memory.into_handle(), 0x4000);
        assert_eq!(
            query_memory(first.addr()).unwrap().0.state,
            MemoryState::FREE
        );
        let second = other.map(MemoryPermission::READ).unwrap();
        // SAFETY: As above.
        assert_eq!(unsafe { second.cast::<u32>().read_volatile() }, 1234);
        other.unmap();
        assert_eq!(other.memory(), None);
        other.unmap();
        other.map(READ_WRITE).unwrap();
    });
}

#[test]
fn shared_memory_has_safe_access() {
    const VERSIONED: usize = 0x100;

    run(|| {
        let mut memory = SharedMemory::create(0x4000, READ_WRITE, MemoryPermission::READ).unwrap();
        memory.map(READ_WRITE).unwrap();
        assert_eq!(memory.read::<[u64; 2]>(0x3FF0), [0; 2]);
        memory.write(0x3FF4, &[1_u32, 2, 3]);
        assert_eq!(memory.read::<[u64; 2]>(0x3FF0), [1 << 32, 3 << 32 | 2]);

        assert_eq!(versioned_size::<u64>(), 24);
        assert_eq!(versioned_size::<[u32; 3]>(), 28);
        assert_eq!(memory.read_versioned::<u64>(VERSIONED), 0);
        for value in 1..4 {
            memory.write_versioned(VERSIONED, &(value << 32 | value));
            assert_eq!(memory.read_versioned::<u64>(VERSIONED), value << 32 | value);
        }
        // The counter, and the copies with the last two values.
        let expected = [3, 0, 2, 2, 3, 3];
        assert_eq!(memory.read::<[u32; 6]>(VERSIONED), expected);
    });
}

#[test]
fn shared_memory_checks_the_access() {
    let access = |permission, access: fn(&SharedMemory)| {
        std::panic::catch_unwind(|| {
            run(move || {
                let mut memory = SharedMemory::create(0x1000, permission, READ_WRITE).unwrap();
                memory.map(permission).unwrap();
                access(&memory);
            });
        })
    };
    assert!(
        access(MemoryPermission::READ, |memory| _ =
            memory.read::<u32>(0xFFC))
        .is_ok()
    );
    assert!(access(MemoryPermission::READ, |memory| memory.write(0, &0_u32)).is_err());
    let fails = |call| assert!(access(READ_WRITE, call).is_err());
    fails(|memory| _ = memory.read::<u64>(0xFFC));
    fails(|memory| _ = memory.read::<u32>(2));
    fails(|memory| _ = memory.read::<u8>(0));
    fails(|memory| memory.write(0x1000, &0_u32));
    fails(|memory| _ = memory.read_versioned::<u32>(0xFF8));
    run(|| {
        let memory = SharedMemory::create(0x1000, READ_WRITE, READ_WRITE).unwrap();
        let read = std::panic::AssertUnwindSafe(|| memory.read::<u32>(0));
        assert!(std::panic::catch_unwind(read).is_err());
    });
}

#[test]
fn transfer_memory_tells_what_is_wrong() {
    run(|| {
        let memory = MemoryBlock::from_unsafe_pool(0x4000).unwrap().leak();
        memory[0x123] = 45;
        let lent = TransferMemory::create(memory, MemoryPermission::NONE).unwrap();
        let handle = lent.into_handle();

        let mut wrong_size = TransferMemory::from_handle(handle, 0x5000);
        let error = wrong_size.map(MemoryPermission::NONE).unwrap_err();
        assert_eq!(error, os::INVALID_TRANSFER_MEMORY_SIZE);

        let mut mapped = TransferMemory::from_handle(wrong_size.into_handle(), 0x4000);
        let error = mapped.map(READ_WRITE).unwrap_err();
        assert_eq!(error, os::INVALID_TRANSFER_MEMORY_STATE);
        mapped.map(MemoryPermission::NONE).unwrap();
        assert_eq!(mapped.read::<[u8; 4]>(0x120), [0, 0, 0, 45]);
        // The kernel always lets others write to it.
        mapped.write(0x120, &[1_u8; 4]);
        assert_eq!(mapped.read::<[u8; 4]>(0x120), [1; 4]);
    });
}

#[test]
fn addresses_get_their_memory_later() {
    run(|| {
        let space = VirtualAddressMemory::<8>::take().unwrap();
        assert!(
            VirtualAddressMemory::<8>::take().is_none(),
            "there is only one"
        );

        let region = space.reserve(0x40_0000).unwrap().as_ptr();
        let state = |address| query_memory(address).unwrap().0.state;
        assert_eq!(state(region.addr()), MemoryState::FREE);
        let start = region.cast::<u8>().wrapping_add(0x1_0000);
        let pages = core::ptr::slice_from_raw_parts_mut(start, 0x2000);
        space.allocate_pages(pages).unwrap();
        assert_eq!(state(pages.addr()), MemoryState::NORMAL);
        assert_eq!(state(pages.addr() + 0x2000), MemoryState::FREE);
        // SAFETY: The page is mapped and has no other user.
        unsafe { start.write(1) };
        // SAFETY: Nothing uses the pages any more.
        unsafe { space.free_pages(pages) }.unwrap();
        assert_eq!(state(pages.addr()), MemoryState::FREE);

        let outside = core::ptr::slice_from_raw_parts_mut(start, 0x40_0000);
        assert_eq!(space.allocate_pages(outside), Err(os::INVALID_PARAMETER));
        // SAFETY: It is not the start of the region, so nothing happens.
        assert_eq!(unsafe { space.free(start) }, Err(os::INVALID_PARAMETER));

        let memory = space.allocate(0x3000).unwrap().as_ptr();
        assert_eq!(state(memory.addr()), MemoryState::NORMAL);
        // SAFETY: Nothing uses the region any more.
        unsafe { space.free(region.cast()) }.unwrap();
        drop(space);
        assert_eq!(state(memory.addr()), MemoryState::FREE);
        assert!(VirtualAddressMemory::<8>::take().is_some());
    });
}
