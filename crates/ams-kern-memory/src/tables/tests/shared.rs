// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Memory that several processes map.

use ams_kern_base::slab::{self, Object};
use ams_kern_core::resource::Resource;

use super::lending::{content, heap, heap_byte, process_with_heap};
use super::*;
use crate::shared::{CodePages, Creator, SharedMemory, TransferPages};

const SIZE: usize = 5 * PAGE_SIZE;
const READ: MemoryPermission = MemoryPermission::READ;
const READ_WRITE: MemoryPermission = MemoryPermission::READ_WRITE;

fn processes() -> [Process; 2] {
    let memory = testing::memory();
    [
        process_with_heap(memory, 0, 8 * PAGE_SIZE),
        Process::with(memory, 1, Flags::ENABLE_ASLR, 32 * MIB),
    ]
}

/// Returns where a process can map something with a state.
fn start(process: &Process, state: State) -> ProcessAddress {
    process.table.region(state.user_state()).start + 16 * PAGE_SIZE
}

fn free_blocks(process: &Process) -> usize {
    process.memory.resources().block_infos.used()
}

#[test]
fn processes_map_shared_memory_with_their_permissions() {
    let _simulation = Simulation::new();
    let [owner, other] = processes();
    let creator = Creator {
        process_id: 80,
        limit: &owner.limit,
        placement: Pool::Application.into(),
    };
    let used = used_memory(&owner.limit);
    let create =
        |size, other| SharedMemory::create(owner.memory, &creator, size, READ_WRITE, other);
    let shared = create(SIZE, READ).unwrap();
    assert_eq!((shared.owner(), shared.size()), (80, SIZE));
    assert_eq!(used_memory(&owner.limit), used + SIZE);

    let at_owner = start(&owner, State::SHARED);
    let at_other = start(&other, State::SHARED);
    let any = create(PAGE_SIZE, MemoryPermission::DONT_CARE).unwrap();
    for permission in [READ, READ_WRITE] {
        any.map(&other.table, 81, at_other, PAGE_SIZE, permission)
            .unwrap();
        any.unmap(&other.table, at_other, PAGE_SIZE).unwrap();
    }
    drop(any);
    slab::destroy_closed();

    let map = |id, size, permission| {
        let (process, address) = if id == 80 {
            (&owner, at_owner)
        } else {
            (&other, at_other)
        };
        shared.map(&process.table, id, address, size, permission)
    };
    assert_eq!(map(80, SIZE - PAGE_SIZE, READ), Err(svc::INVALID_SIZE));
    let wrong = Err(svc::INVALID_NEW_MEMORY_PERMISSION);
    assert_eq!(map(80, SIZE, READ), wrong);
    assert_eq!(map(81, SIZE, READ_WRITE), wrong);
    map(80, SIZE, READ_WRITE).unwrap();
    map(81, SIZE, READ).unwrap();
    assert_eq!(map(81, SIZE, READ), Err(svc::INVALID_CURRENT_MEMORY));
    assert_eq!(content(&other.table, at_other, SIZE), [0; SIZE]);
    for (process, address, permission) in [
        (&owner, at_owner, Permission::USER_READ_WRITE),
        (&other, at_other, Permission::USER_READ),
    ] {
        let info = process.table.query(address).unwrap();
        assert_eq!((info.state, info.size), (State::SHARED, SIZE));
        assert_eq!(info.permission, permission);
    }

    // The pages stay until the other process ends, but they no longer count.
    let free = owner.memory.manager().free_size();
    let unmap = |size| shared.unmap(&owner.table, at_owner, size);
    assert_eq!(unmap(SIZE + 1), Err(svc::INVALID_SIZE));
    unmap(SIZE).unwrap();
    assert_eq!(unmap(SIZE), Err(svc::INVALID_CURRENT_MEMORY));
    drop(shared);
    slab::destroy_closed();
    assert_eq!(used_memory(&owner.limit), used);
    assert_eq!(owner.memory.manager().free_size(), free);
    Process::end_all([owner, other]);
}

#[test]
fn shared_memory_needs_a_place_and_a_limit() {
    let _simulation = Simulation::new();
    let [owner, other] = processes();
    let creator = Creator {
        process_id: 80,
        limit: &other.limit,
        placement: Pool::Application.into(),
    };
    let create = |size| SharedMemory::create(owner.memory, &creator, size, READ, READ);
    let before = Snapshot::new(&other);
    let used = free_blocks(&owner);
    assert_eq!(create(33 * MIB).err(), Some(svc::LIMIT_REACHED));
    other
        .limit
        .set_limit(Resource::PhysicalMemory, 64 * MIB as i64)
        .unwrap();
    assert_eq!(create(41 * MIB).err(), Some(svc::OUT_OF_MEMORY));
    let shortage = Shortage::of_block_infos(Shortage::none(owner.memory), 0);
    assert_eq!(create(PAGE_SIZE).err(), Some(svc::OUT_OF_RESOURCE));
    drop(shortage);
    slab::destroy_closed();
    assert_eq!(Snapshot::new(&other), before);

    let all: Vec<_> = (0..SharedMemory::slab().free())
        .map(|_| create(PAGE_SIZE).unwrap())
        .collect();
    assert_eq!(create(PAGE_SIZE).err(), Some(svc::OUT_OF_RESOURCE));
    drop(all);
    slab::destroy_closed();
    assert_eq!(Snapshot::new(&other), before);
    assert_eq!(free_blocks(&owner), used);
    Process::end_all([owner, other]);
}

#[test]
fn transferred_pages_come_back_to_their_owner() {
    let _simulation = Simulation::new();
    let [owner, other] = processes();
    let source = heap(&owner) + PAGE_SIZE;
    let before = Snapshot::new(&owner);
    for (permission, state) in [
        (MemoryPermission::empty(), State::TRANSFERED),
        (READ, State::SHARED_TRANSFERED),
        (READ_WRITE, State::SHARED_TRANSFERED),
    ] {
        let pages = TransferPages::take(&owner.table, source, SIZE, permission).unwrap();
        assert_eq!((pages.address(), pages.size()), (source, SIZE));
        let info = owner.table.query(source).unwrap();
        assert_eq!((info.address, info.size), (source, SIZE));
        assert!(info.attribute.contains(Attribute::LOCKED));
        assert_eq!(info.permission, permission.into());
        let again = TransferPages::take(&owner.table, source, SIZE, permission);
        assert_eq!(again.err(), Some(svc::INVALID_CURRENT_MEMORY));

        let address = start(&other, state);
        let map = |size, permission| pages.map(&other.table, address, size, permission);
        let unmap = |size| pages.unmap(&other.table, address, size);
        let wrong = if permission == READ { READ_WRITE } else { READ };
        assert_eq!(map(PAGE_SIZE, wrong), Err(svc::INVALID_SIZE));
        assert_eq!(map(SIZE, wrong), Err(svc::INVALID_STATE));
        assert_eq!(unmap(SIZE), Err(svc::INVALID_CURRENT_MEMORY));
        map(SIZE, permission).unwrap();
        assert_eq!(map(SIZE, permission), Err(svc::INVALID_STATE));
        let info = other.table.query(address).unwrap();
        assert_eq!((info.state, info.size), (state, SIZE));
        assert_eq!(info.permission, Permission::USER_READ_WRITE);
        let expected: Vec<_> = (0..SIZE).map(|at| heap_byte(PAGE_SIZE + at)).collect();
        assert_eq!(content(&other.table, address, SIZE), expected);
        assert_eq!(unmap(PAGE_SIZE), Err(svc::INVALID_SIZE));
        unmap(SIZE).unwrap();

        let run = || map(SIZE, permission);
        check_shortages(&other, run, || unmap(SIZE).unwrap());
        pages.give_back(&owner.table);
        assert_eq!(Snapshot::new(&owner), before);
    }
    let run = || {
        TransferPages::take(&owner.table, source, SIZE, READ)
            .map(|pages| pages.give_back(&owner.table))
    };
    check_shortages(&owner, run, || {});
    Process::end_all([owner, other]);
}

#[test]
fn pages_that_are_still_mapped_do_not_come_back() {
    let _simulation = Simulation::new();
    let [owner, other] = processes();
    let source = heap(&owner);
    let address = start(&other, State::TRANSFERED);
    let none = MemoryPermission::empty();
    let pages = TransferPages::take(&owner.table, source, PAGE_SIZE, none).unwrap();
    pages.map(&other.table, address, PAGE_SIZE, none).unwrap();
    pages.give_back(&owner.table);

    let address = start(&owner, State::GENERATED_CODE);
    let pages = CodePages::take(&owner.table, source + PAGE_SIZE, PAGE_SIZE).unwrap();
    pages
        .map_for_owner(&owner.table, address, PAGE_SIZE, true)
        .unwrap();
    pages.give_back(&owner.table);

    for address in [source, source + PAGE_SIZE] {
        let info = owner.table.query(address).unwrap();
        assert_eq!((info.address, info.size), (address, PAGE_SIZE));
        assert!(info.attribute.contains(Attribute::LOCKED));
    }
    Process::end_all([owner, other]);
}

#[test]
fn code_memory_has_two_places() {
    let _simulation = Simulation::new();
    let [owner, other] = processes();
    let source = heap(&owner) + PAGE_SIZE;
    let before = Snapshot::new(&owner);
    let pages = CodePages::take(&owner.table, source, SIZE).unwrap();
    assert_eq!((pages.address(), pages.size()), (source, SIZE));
    assert_eq!(content(&owner.table, source, SIZE), [0xFF; SIZE]);
    let info = owner.table.query(source).unwrap();
    assert!(info.attribute.contains(Attribute::LOCKED));
    assert!(!info.permission.contains(Permission::USER_READ));

    let for_other = start(&other, State::CODE_OUT);
    let for_owner = start(&owner, State::GENERATED_CODE);
    let map = |size| pages.map(&other.table, for_other, size);
    let unmap = |size| pages.unmap(&other.table, for_other, size);
    let map_for_owner =
        |size, is_executable| pages.map_for_owner(&owner.table, for_owner, size, is_executable);
    let unmap_from_owner = |size| pages.unmap_from_owner(&owner.table, for_owner, size);
    assert_eq!(map(PAGE_SIZE), Err(svc::INVALID_SIZE));
    assert_eq!(map_for_owner(PAGE_SIZE, true), Err(svc::INVALID_SIZE));
    check_shortages(&other, || map(SIZE), || unmap(SIZE).unwrap());
    check_shortages(
        &owner,
        || map_for_owner(SIZE, true),
        || unmap_from_owner(SIZE).unwrap(),
    );
    for (is_executable, permission) in [
        (false, Permission::USER_READ),
        (true, Permission::USER_READ_EXECUTE),
    ] {
        map(SIZE).unwrap();
        map_for_owner(SIZE, is_executable).unwrap();
        assert_eq!(map(SIZE), Err(svc::INVALID_STATE));
        let again = map_for_owner(SIZE, is_executable);
        assert_eq!(again, Err(svc::INVALID_STATE));
        let info = other.table.query(for_other).unwrap();
        assert_eq!((info.state, info.size), (State::CODE_OUT, SIZE));
        assert_eq!(info.permission, Permission::USER_READ_WRITE);
        let info = owner.table.query(for_owner).unwrap();
        assert_eq!((info.state, info.size), (State::GENERATED_CODE, SIZE));
        assert_eq!(info.permission, permission);
        assert_eq!(unmap(PAGE_SIZE), Err(svc::INVALID_SIZE));
        assert_eq!(unmap_from_owner(PAGE_SIZE), Err(svc::INVALID_SIZE));
        unmap(SIZE).unwrap();
        unmap_from_owner(SIZE).unwrap();
        assert_eq!(unmap(SIZE), Err(svc::INVALID_CURRENT_MEMORY));
    }
    pages.give_back(&owner.table);
    assert_eq!(Snapshot::new(&owner), before);
    Process::end_all([owner, other]);
}
