// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::sync::atomic::AtomicU32;
use core::sync::atomic::Ordering::Relaxed;

use ams_kern_arch::user::simulated;

use super::lending::{content, heap, heap_byte, process_with_heap};
use super::*;

const READABLE: Expected =
    Expected::flags(State::LINEAR_MAPPED).permission(Permission::USER_READ, Permission::USER_READ);
const WRITABLE: Expected = Expected::flags(State::LINEAR_MAPPED)
    .permission(Permission::USER_READ_WRITE, Permission::USER_READ_WRITE);

/// Where the simulated current process has its memory. Other tests use other
/// addresses.
const CURRENT: u64 = 0x4_5000_0000;

#[test]
fn the_current_process_gets_copies() {
    let _simulation = Simulation::new();
    simulated::map(CURRENT, 4);
    let size = 6 * PAGE_SIZE;
    let process = process_with_heap(testing::memory(), 0, size);
    let table = &process.table;
    let heap = heap(&process);
    let current = ProcessAddress::new(CURRENT);
    for (from, size, to) in [
        (0, 1, 7),
        (3, 2 * PAGE_SIZE, 0),
        (PAGE_SIZE - 5, 10, 0xFFB),
        (PAGE_SIZE, 3 * PAGE_SIZE + 9, 0x80),
    ] {
        table
            .copy_to_current(current + to, heap + from, size, &READABLE)
            .unwrap();
        let copy = simulated::load(CURRENT + to as u64, size);
        assert!(copy.into_iter().eq((from..from + size).map(heap_byte)));

        let bytes: Vec<u8> = (0..size).map(|index| index as u8 ^ 0x5A).collect();
        simulated::store(CURRENT + to as u64, &bytes);
        table
            .copy_from_current(heap + from, current + to, size, &WRITABLE)
            .unwrap();
        assert_eq!(content(table, heap + from, size), bytes);
        let original: Vec<u8> = (from..from + size).map(heap_byte).collect();
        simulated::store(CURRENT + to as u64, &original);
        table
            .copy_from_current(heap + from, current + to, size, &WRITABLE)
            .unwrap();
    }
    let error = Err(svc::INVALID_CURRENT_MEMORY);
    let end = current + 4 * PAGE_SIZE;
    // The current process has no memory there.
    assert_eq!(table.copy_to_current(end - 1, heap, 2, &READABLE), error);
    assert_eq!(table.copy_from_current(heap, end - 1, 2, &WRITABLE), error);
    assert_eq!(
        table.copy_to_current(current, heap + size - 1, 2, &READABLE),
        error
    );
    assert_eq!(table.copy_to_current(current, heap, 0, &READABLE), error);
    let permission = MemoryPermission::READ;
    table
        .set_memory_permission(heap, PAGE_SIZE, permission)
        .unwrap();
    assert_eq!(table.copy_from_current(heap, current, 1, &WRITABLE), error);
    assert_eq!(table.copy_to_current(current, heap, 1, &READABLE), Ok(()));
    let uncached = Attribute::UNCACHED;
    table
        .set_memory_attribute(heap, PAGE_SIZE, uncached, uncached)
        .unwrap();
    assert_eq!(table.copy_to_current(current, heap, 1, &READABLE), error);
    process.end();
}

#[test]
fn messages_are_copied_as_words() {
    let _simulation = Simulation::new();
    let process = process_with_heap(testing::memory(), 0, 3 * PAGE_SIZE);
    let table = &process.table;
    let heap = heap(&process);
    let words: Vec<AtomicU32> = (0..64).map(AtomicU32::new).collect();
    // The copy goes over the end of a page, inside of a word.
    let address = heap + PAGE_SIZE - 0x7E;
    table.copy_to_kernel(&words, address, &READABLE).unwrap();
    for (index, word) in words.iter().enumerate() {
        let offset = PAGE_SIZE - 0x7E + index * 4;
        let bytes = [0, 1, 2, 3].map(|byte| heap_byte(offset + byte));
        assert_eq!(word.swap(index as u32, Relaxed), u32::from_le_bytes(bytes));
    }
    table.copy_from_kernel(address, &words, &WRITABLE).unwrap();
    let bytes = content(table, address, 256);
    assert!(
        bytes
            .chunks(4)
            .enumerate()
            .all(|(index, bytes)| bytes == [index as u8, 0, 0, 0])
    );
    let error = Err(svc::INVALID_CURRENT_MEMORY);
    let end = heap + 3 * PAGE_SIZE - 4;
    assert_eq!(table.copy_to_kernel(&words[..2], end, &READABLE), error);
    assert_eq!(table.copy_from_kernel(end, &words[..1], &WRITABLE), Ok(()));
    process.end();
}

#[test]
fn tables_are_copied_in_parts() {
    let _simulation = Simulation::new();
    let memory = testing::memory();
    let size = 40 * PAGE_SIZE;
    let sender = process_with_heap(memory, 0, size);
    let receiver = process_with_heap(memory, 1, size);
    let (from, to) = (heap(&sender), heap(&receiver));
    let mut model: Vec<u8> = (0..size).map(heap_byte).collect();
    let mut random = TinyMt::from_seed(99);
    for _ in 0..60 {
        let mut below = |end: usize| random.next_u32() as usize % end;
        let (old, new) = (below(size), below(size));
        let size = 1 + below(size - old.max(new));
        let expected = [Some(&WRITABLE), None][below(2)];
        sender
            .table
            .copy_to_table(
                &receiver.table,
                to + new,
                from + old,
                size,
                &READABLE,
                expected,
            )
            .unwrap();
        for index in 0..size {
            model[new + index] = heap_byte(old + index);
        }
    }
    assert_eq!(content(&receiver.table, to, size), model);

    let error = Err(svc::INVALID_CURRENT_MEMORY);
    let permission = MemoryPermission::empty();
    receiver
        .table
        .set_memory_permission(to, PAGE_SIZE, permission)
        .unwrap();
    let copy = |to, expected| {
        sender
            .table
            .copy_to_table(&receiver.table, to, from, 1, &READABLE, expected)
    };
    assert_eq!(copy(to, Some(&WRITABLE)), error);
    assert_eq!(copy(to, None), Ok(()));
    // Nothing is mapped there.
    assert_eq!(copy(to + size, None), error);
    // A table can also be copied to itself.
    receiver
        .table
        .copy_to_table(&receiver.table, to + PAGE_SIZE, to, 9, &Expected::ANY, None)
        .unwrap();
    assert_eq!(
        content(&receiver.table, to + PAGE_SIZE, 9),
        content(&receiver.table, to, 9)
    );
    Process::end_all([sender, receiver]);
}
