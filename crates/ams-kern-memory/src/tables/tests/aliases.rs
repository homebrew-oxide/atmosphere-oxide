// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use super::lending::{content, heap, heap_byte, process_with_heap};
use super::*;

const HIDDEN: Permission = Permission::KERNEL_READ.union(Permission::NOT_MAPPED);
const READ_WRITE: Permission = Permission::USER_READ_WRITE;

#[test]
fn a_stack_hides_its_memory() {
    let _simulation = Simulation::new();
    let size = 40 * PAGE_SIZE;
    let process = process_with_heap(testing::memory(), 0, size);
    let table = &process.table;
    let from = heap(&process) + PAGE_SIZE;
    let to = table.region(MemoryState::STACK).start + 5 * PAGE_SIZE;
    let size = size - 2 * PAGE_SIZE;
    table.map_stack(to, from, size).unwrap();
    let info = table.query(from).unwrap();
    assert_eq!((info.address, info.size), (from, size));
    assert_eq!(
        (info.permission, info.attribute),
        (HIDDEN, Attribute::LOCKED)
    );
    let info = table.query(to).unwrap();
    assert_eq!((info.address, info.size), (to, size));
    assert_eq!((info.state, info.permission), (State::STACK, READ_WRITE));
    assert!(
        content(table, to, 3)
            .into_iter()
            .eq((PAGE_SIZE..).map(heap_byte).take(3))
    );
    check_permissions(table, &Region::new(from, size));

    let error = Err(svc::INVALID_CURRENT_MEMORY);
    assert_eq!(table.map_stack(to + size, from, PAGE_SIZE), error);
    assert_eq!(table.map_stack(to, from - PAGE_SIZE, PAGE_SIZE), error);
    assert_eq!(table.unmap_stack(to, from - PAGE_SIZE, size), error);
    // These are other pages.
    let result = table.unmap_stack(to, from + PAGE_SIZE, PAGE_SIZE);
    assert_eq!(result, Err(svc::INVALID_MEMORY_REGION));
    // The parts can end in another order.
    let half = size / 2;
    table.unmap_stack(to + half, from + half, half).unwrap();
    table.unmap_stack(to, from, half).unwrap();
    let info = table.query(from).unwrap();
    assert_eq!((info.size, info.permission), (40 * PAGE_SIZE, READ_WRITE));

    check_shortages(
        &process,
        || table.map_stack(to, from, size),
        || table.unmap_stack(to, from, size).unwrap(),
    );
    table.map_stack(to, from, size).unwrap();
    check_shortages(
        &process,
        || table.unmap_stack(to + PAGE_SIZE, from + PAGE_SIZE, size - 2 * PAGE_SIZE),
        || {
            let size = size - 2 * PAGE_SIZE;
            table
                .map_stack(to + PAGE_SIZE, from + PAGE_SIZE, size)
                .unwrap();
        },
    );
    process.end();
}

#[test]
fn code_can_come_from_the_heap() {
    let _simulation = Simulation::new();
    let size = 32 * PAGE_SIZE;
    let process = process_with_heap(testing::memory(), 0, size);
    let table = &process.table;
    let from = heap(&process);
    let to = table.region(MemoryState::ALIAS_CODE).start + 3 * PAGE_SIZE;
    let result = table.map_code(from + size, from, PAGE_SIZE);
    assert_eq!(result, Err(svc::INVALID_MEMORY_REGION));
    table.map_code(to, from, size).unwrap();
    let info = table.query(to).unwrap();
    assert_eq!((info.state, info.permission), (State::ALIAS_CODE, HIDDEN));

    // The program and its data get other permissions, and are unmapped together.
    let half = size / 2;
    for (offset, permission) in [
        (0, MemoryPermission::READ_EXECUTE),
        (half, MemoryPermission::READ_WRITE),
    ] {
        table
            .set_process_memory_permission(to + offset, half, permission)
            .unwrap();
    }
    assert_eq!(
        table.query(to + half).unwrap().state,
        State::ALIAS_CODE_DATA
    );
    check_permissions(table, &Region::new(to, size));
    let result = table.unmap_code(to + PAGE_SIZE, from, PAGE_SIZE);
    assert_eq!(result, Err(svc::INVALID_MEMORY_REGION));
    check_shortages(
        &process,
        || table.unmap_code(to + PAGE_SIZE, from + PAGE_SIZE, size - 2 * PAGE_SIZE),
        || {
            let size = size - 2 * PAGE_SIZE;
            table
                .map_code(to + PAGE_SIZE, from + PAGE_SIZE, size)
                .unwrap();
        },
    );
    table.unmap_code(to, from, size).unwrap();
    let info = table.query(from).unwrap();
    assert_eq!((info.size, info.permission), (size, READ_WRITE));
    process.end();
}

#[test]
fn locks_check_that_the_pages_are_the_same() {
    let _simulation = Simulation::new();
    let size = 32 * PAGE_SIZE;
    let process = process_with_heap(testing::memory(), 0, size);
    let table = &process.table;
    let start = heap(&process);
    let half = size / 2;
    let code = table.lock_for_code_memory(start, half).unwrap();
    let permission = MemoryPermission::READ;
    let transfer = table
        .lock_for_transfer_memory(start + half, half, permission)
        .unwrap();
    assert_eq!(
        table.query(start).unwrap().permission.user_permission(),
        MemoryPermission::empty()
    );
    assert_eq!(
        table.query(start + half).unwrap().permission,
        Permission::USER_READ
    );
    let error = Err(svc::INVALID_CURRENT_MEMORY);
    assert_eq!(
        table.lock_for_message(start, PAGE_SIZE),
        Err(svc::INVALID_CURRENT_MEMORY)
    );
    assert_eq!(
        table.unlock_for_code_memory(start, size, code.group()),
        error
    );
    let result = table.unlock_for_code_memory(start, half, transfer.group());
    assert_eq!(result, Err(svc::INVALID_MEMORY_REGION));
    table
        .unlock_for_code_memory(start, half, code.group())
        .unwrap();
    table
        .unlock_for_transfer_memory(start + half, half, transfer.group())
        .unwrap();
    drop((code, transfer));

    let first = table
        .lock_for_message(start + PAGE_SIZE, PAGE_SIZE)
        .unwrap();
    assert_eq!(table.physical_address(start + PAGE_SIZE), Some(first));
    table
        .unlock_for_message(start + PAGE_SIZE, PAGE_SIZE)
        .unwrap();
    assert_eq!(table.query(start).unwrap().size, size);
    check_shortages(
        &process,
        || {
            let pages = table.lock_for_code_memory(start + PAGE_SIZE, PAGE_SIZE)?;
            table.unlock_for_code_memory(start + PAGE_SIZE, PAGE_SIZE, pages.group())
        },
        || {},
    );
    process.end();
}
