// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use super::lending::content;
use super::*;

const READ_WRITE: Permission = Permission::USER_READ_WRITE;

#[test]
fn memory_fills_the_gaps_of_a_range() {
    let _simulation = Simulation::new();
    let process = Process::new();
    let table = &process.table;
    let start = table.region(MemoryState::IPC).start;
    let page = |index: usize| start + index * PAGE_SIZE;
    for (first, count) in [(4, 3), (10, 1), (12, 20)] {
        table.map_memory(page(first), count * PAGE_SIZE, 1).unwrap();
    }
    assert_eq!(table.normal_memory_size(), 24 * PAGE_SIZE);
    check_shortages(
        &process,
        || table.map_memory(page(0), 40 * PAGE_SIZE, 1),
        || {
            assert_eq!(table.normal_memory_size(), 40 * PAGE_SIZE);
            assert_eq!(table.query(start).unwrap().size, 40 * PAGE_SIZE);
            for (first, count) in [(0, 4), (7, 3), (11, 1), (32, 8)] {
                table.unmap_memory(page(first), count * PAGE_SIZE).unwrap();
            }
        },
    );
    // A range with all of it changes nothing.
    let before = Snapshot::new(&process);
    table.map_memory(page(12), 20 * PAGE_SIZE, 1).unwrap();
    assert_eq!(Snapshot::new(&process), before);
    assert_eq!(
        table.map_memory(page(100), 32 * MIB, 1),
        Err(svc::LIMIT_REACHED)
    );
    assert_eq!(Snapshot::new(&process), before);

    check_shortages(
        &process,
        || table.unmap_memory(page(5), 20 * PAGE_SIZE),
        || {
            assert_eq!(table.normal_memory_size(), 8 * PAGE_SIZE);
            for (first, count) in [(5, 2), (10, 1), (12, 13)] {
                table.map_memory(page(first), count * PAGE_SIZE, 1).unwrap();
            }
        },
    );
    let permission = MemoryPermission::READ;
    table
        .set_memory_permission(page(13), PAGE_SIZE, permission)
        .unwrap();
    let pages = table
        .lock_for_transfer_memory(page(20), PAGE_SIZE, permission)
        .unwrap();
    let result = table.unmap_memory(page(0), 40 * PAGE_SIZE);
    assert_eq!(result, Err(svc::INVALID_CURRENT_MEMORY));
    table
        .unlock_for_transfer_memory(page(20), PAGE_SIZE, pages.group())
        .unwrap();
    drop(pages);
    // The permission makes no difference.
    table.unmap_memory(page(0), 40 * PAGE_SIZE).unwrap();
    assert_eq!(used_memory(&process.limit), 0);
    assert_eq!(table.query(start).unwrap().state, State::FREE);
    process.end();
}

#[test]
fn other_limits_pay_for_some_memory() {
    let _simulation = Simulation::new();
    let memory = testing::memory();
    let insecure_limit = limit(MIB);
    memory.set_insecure_limit(insecure_limit.clone());
    let unsafe_memory = memory.unsafe_memory();
    let process = Process::with(memory, 0, Flags::ENABLE_ASLR, 0);
    let table = &process.table;
    let address = table.region(MemoryState::ALIAS_CODE).start;
    let other = address + 4 * MIB;
    let size = 64 * PAGE_SIZE;

    let result = table.map_unsafe_memory(address, size);
    assert_eq!(result, Err(svc::LIMIT_REACHED));
    unsafe_memory.set_limit(size + PAGE_SIZE).unwrap();
    table.map_unsafe_memory(address, size).unwrap();
    assert_eq!(table.query(address).unwrap().state, State::NORMAL);
    assert_eq!(unsafe_memory.current(), size);
    assert_eq!(unsafe_memory.set_limit(size - 1), Err(svc::LIMIT_REACHED));
    let error = Err(svc::INVALID_CURRENT_MEMORY);
    assert_eq!(table.map_unsafe_memory(address, PAGE_SIZE), error);
    assert_eq!(unsafe_memory.current(), size);
    assert_eq!(table.unmap_unsafe_memory(address, size + PAGE_SIZE), error);
    table.unmap_unsafe_memory(address, 4 * PAGE_SIZE).unwrap();
    assert_eq!(unsafe_memory.current(), 60 * PAGE_SIZE);

    table.map_insecure_memory(other, MIB).unwrap();
    assert_eq!(used_memory(&insecure_limit), MIB);
    let info = table.query(other).unwrap();
    assert_eq!((info.state, info.permission), (State::INSECURE, READ_WRITE));
    let physical = table.physical_address(other).unwrap();
    assert_eq!(memory.manager().pool_of(physical), Pool::SystemNonSecure);
    let result = table.map_insecure_memory(other + MIB, PAGE_SIZE);
    assert_eq!(result, Err(svc::OUT_OF_MEMORY));
    table.unmap_insecure_memory(other, MIB / 2).unwrap();
    assert_eq!(table.unmap_insecure_memory(other, MIB), error);
    assert_eq!(used_memory(&insecure_limit), MIB / 2);
    let end = other + MIB / 2;
    check_shortages(
        &process,
        || table.map_insecure_memory(other, MIB / 2),
        || table.unmap_insecure_memory(other, MIB / 2).unwrap(),
    );
    assert_eq!(content(table, end, 2), [0, 0]);

    process.end();
    assert_eq!(unsafe_memory.current(), 0);
    assert_eq!(used_memory(&insecure_limit), 0);
}

#[test]
fn memory_of_another_process_is_compared() {
    let _simulation = Simulation::new();
    let memory = testing::memory();
    let owner = Process::with(memory, 0, Flags::ENABLE_ASLR, 32 * MIB);
    let user = Process::with(memory, 1, Flags::ENABLE_ASLR, 32 * MIB);
    let num_pages = 24;
    let size = num_pages * PAGE_SIZE;
    owner
        .table
        .map_new_at(CODE, num_pages, State::CODE_DATA, READ_WRITE)
        .unwrap();
    let pages = owner
        .table
        .open_group(CODE, num_pages, &Expected::flags(State::CAN_MAP_PROCESS))
        .unwrap();
    let address = user.table.region(MemoryState::SHARED_CODE).start;
    user.table
        .map_group(address, pages.group(), State::SHARED_CODE, READ_WRITE)
        .unwrap();
    drop(pages);
    let unmap = |address, size, from| {
        user.table
            .unmap_process_memory(address, size, &owner.table, from)
    };
    let result = unmap(address, PAGE_SIZE, CODE + PAGE_SIZE);
    assert_eq!(result, Err(svc::INVALID_MEMORY_REGION));
    let result = unmap(address, size + PAGE_SIZE, CODE);
    assert_eq!(result, Err(svc::INVALID_CURRENT_MEMORY));
    unmap(address + PAGE_SIZE, PAGE_SIZE, CODE + PAGE_SIZE).unwrap();
    let rest = 2 * PAGE_SIZE;
    unmap(address + rest, size - rest, CODE + rest).unwrap();
    unmap(address, PAGE_SIZE, CODE).unwrap();
    assert_eq!(check_entries(&user.table), 0);
    Process::end_all([owner, user]);
}
