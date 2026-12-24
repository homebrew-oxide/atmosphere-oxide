// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Heaps on real memory. Every block holds a pattern that must survive.

use std::alloc::Layout;
use std::mem::MaybeUninit;
use std::ptr::NonNull;

use ams_lmem::{DebugFill, Direction, ExpHeap, HeapOptions, UnitHeap};
use ams_util::TinyMt;

fn memory(size: usize) -> Vec<MaybeUninit<u8>> {
    vec![MaybeUninit::uninit(); size]
}

fn write(block: NonNull<u8>, size: usize, byte: u8) {
    // SAFETY: The tests only pass blocks in use with their real size.
    unsafe { block.write_bytes(byte, size) };
}

fn holds(block: NonNull<u8>, size: usize, byte: u8) -> bool {
    // SAFETY: The tests only pass blocks in use with their real size, and have written all of it.
    let content = unsafe { NonNull::slice_from_raw_parts(block, size).as_ref() };
    content.iter().all(|&value| value == byte)
}

#[test]
fn blocks_do_not_overlap() {
    for seed in 0..10 {
        let mut random = TinyMt::from_seed(seed);
        let mut memory = memory(0x8001);
        let mut heap = ExpHeap::new(&mut memory[1..], HeapOptions::default()).unwrap();
        let whole = heap.total_free_size();
        let mut blocks: Vec<(NonNull<u8>, usize, u8)> = Vec::new();
        for step in 0..600 {
            let number = random.next_u32() as usize;
            if number.is_multiple_of(2) || blocks.is_empty() {
                let layout =
                    Layout::from_size_align(number / 2 % 0x500, 1 << (number / 0x10000 % 8));
                if let Some(block) = heap.allocate(layout.unwrap()) {
                    // SAFETY: The block is new.
                    let size = unsafe { heap.block_info(block) }.size;
                    write(block, size, step as u8);
                    blocks.push((block, size, step as u8));
                }
            } else {
                let index = number / 2 % blocks.len();
                let (block, size, byte) = blocks[index];
                assert!(holds(block, size, byte));
                if number.is_multiple_of(3) {
                    // SAFETY: The block is in use, and it is filled again.
                    if let Some(size) = unsafe { heap.resize(block, number / 0x10000 % 0x500) } {
                        write(block, size, byte);
                        blocks[index].1 = size;
                    }
                } else {
                    blocks.swap_remove(index);
                    // SAFETY: The block is in use, and it is no longer in the list.
                    unsafe { heap.free(block) };
                }
            }
        }
        assert_eq!(heap.used_blocks().count(), blocks.len());
        for (block, size, byte) in blocks {
            assert!(holds(block, size, byte));
            assert!(heap.contains(block.as_ptr()));
            // SAFETY: The block is in use.
            unsafe { heap.free(block) };
        }
        assert_eq!(heap.total_free_size(), whole);
    }
}

#[test]
fn options_fill_memory() {
    let mut memory = memory(0x400);
    let options = HeapOptions {
        zero_allocated: true,
        debug_fill: Some(DebugFill::default()),
    };
    let mut heap = ExpHeap::new(&mut memory, options).unwrap();
    heap.set_group(7);
    let layout = Layout::from_size_align(0x40, 0x40).unwrap();
    for direction in [Direction::Front, Direction::Back] {
        let block = heap.allocate_from(layout, direction).unwrap();
        // SAFETY: The block is new.
        let info = unsafe { heap.block_info(block) };
        assert!(info.size >= 0x40);
        assert_eq!((info.group, info.direction), (7, direction));
        assert!(holds(block, info.size, 0));
        write(block, info.size, 0xFF);
        // SAFETY: The block is in use.
        unsafe { heap.free(block) };
    }
}

#[test]
fn heaps_have_their_own_patterns() {
    let layout = Layout::from_size_align(0x40, 0x10).unwrap();
    let custom = DebugFill {
        allocated: 0x1111_1111,
        freed: 0x2222_2222,
        ..DebugFill::default()
    };
    for (fill, allocated, freed) in [(DebugFill::default(), 0xF3, 0xD3), (custom, 0x11, 0x22)] {
        let mut memory = memory(0x400);
        let options = HeapOptions {
            debug_fill: Some(fill),
            ..HeapOptions::default()
        };
        let mut heap = ExpHeap::new(&mut memory, options).unwrap();
        let first = heap.allocate(layout).unwrap();
        assert!(holds(first, 0x40, allocated));
        // The block after it keeps the rest of the memory apart.
        let second = heap.allocate(layout).unwrap();
        // SAFETY: The block is in use.
        unsafe { heap.free(first) };
        assert!(holds(first, 0x40, freed));
        assert!(holds(second, 0x40, allocated));
    }
}

#[test]
fn empty_heap_gets_memory_later() {
    let mut memory = memory(0x1000);
    let mut heap = ExpHeap::empty();
    let layout = Layout::new::<u64>();
    assert_eq!(heap.allocate(layout), None);
    assert_eq!(heap.allocatable_size(8), 0);
    heap.init(&mut memory);
    assert!(heap.allocate(layout).is_some());
    let end = heap.take_end().unwrap();
    end.fill(MaybeUninit::new(1));
    assert_eq!(heap.allocate(layout), None);
    assert!(ExpHeap::new(&mut [MaybeUninit::uninit(); 0x20], HeapOptions::default()).is_none());
}

#[test]
fn units_come_back() {
    let mut memory = memory(UnitHeap::required_size(0x18, 5, 0x10));
    let options = HeapOptions {
        debug_fill: Some(DebugFill::default()),
        ..HeapOptions::default()
    };
    let mut heap = UnitHeap::new(&mut memory, 0x18, 0x10, options).unwrap();
    assert_eq!((heap.unit_size(), heap.alignment()), (0x20, 0x10));
    assert_eq!(heap.free_count(), 5);
    let units: Vec<_> = std::iter::from_fn(|| heap.allocate()).collect();
    assert_eq!(
        (units.len(), heap.used_count(), heap.free_count()),
        (5, 5, 0)
    );
    for (index, &unit) in units.iter().enumerate() {
        assert_eq!(unit.addr().get() % 0x10, 0);
        assert!(heap.contains(unit.as_ptr()));
        write(unit, 0x20, index as u8);
    }
    for (index, &unit) in units.iter().enumerate() {
        assert!(holds(unit, 0x20, index as u8));
        // SAFETY: The unit is in use.
        unsafe { heap.free(unit) };
    }
    assert_eq!(heap.allocate(), units.last().copied());
    heap.forget_free_units();
    assert_eq!(heap.allocate(), None);
}

#[test]
fn unit_heap_grows() {
    let mut memory = memory(0x100);
    let start = memory.as_ptr().align_offset(0x10);
    let (first, second) = memory[start..start + 0xC0].split_at_mut(0x40);
    let mut heap = UnitHeap::new(first, 0x20, 0x10, HeapOptions::default()).unwrap();
    assert_eq!(heap.free_count(), 2);
    let unit = heap.allocate().unwrap();
    heap.extend(second);
    assert_eq!(heap.free_count(), 5);
    write(unit, 0x20, 1);
    let units: Vec<_> = std::iter::from_fn(|| heap.allocate()).collect();
    units.iter().for_each(|&unit| write(unit, 0x20, 2));
    assert_eq!(units.len(), 5);
    assert!(holds(unit, 0x20, 1));
}

#[test]
#[should_panic(expected = "the block is not in this heap")]
fn unit_heap_notices_a_wrong_address() {
    let mut memory = memory(0x100);
    let mut heap = UnitHeap::new(&mut memory, 0x20, 0x10, HeapOptions::default()).unwrap();
    let inside = heap
        .allocate()
        .unwrap()
        .map_addr(|unit| unit.saturating_add(8));
    // SAFETY: This breaks the contract, but the heap notices it before it touches the memory.
    unsafe { heap.free(inside) };
}
