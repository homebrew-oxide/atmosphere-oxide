// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_kern_core::address::{PAGE_SIZE, PhysicalAddress};
use ams_kern_core::memory::State;
use ams_kern_memory::shared::Creator;
use ams_svc::{IoPoolType, MemoryMapping, MemoryPermission, MemoryState};

use super::*;
use crate::memory;

const READ: MemoryPermission = MemoryPermission::READ;
const READ_WRITE: MemoryPermission = MemoryPermission::READ_WRITE;
const SIZE: usize = 3 * PAGE_SIZE;

/// Runs a process with a heap until its end.
fn run(main: impl Fn() + Send + Sync + 'static) {
    run_to_end(&new_process(WITH_HEAP, &CALLS, move |_| main()));
}

/// Returns a free place for a kind of memory in the current process.
fn place(state: MemoryState) -> ProcessAddress {
    let process = current::process();
    process.page_table().region(state).start + 0x10 * PAGE_SIZE
}

/// Runs `test`, which cannot use up memory.
fn check_memory(test: impl FnOnce() + Send + 'static) {
    let kernel = Kernel::new();
    let free = memory::get().manager().free_size();
    kernel.run(test);
    kernel.run(move || assert_eq!(memory::get().manager().free_size(), free));
}

#[test]
fn regions_belong_to_one_pool_and_one_process() {
    const START: PhysicalAddress = PhysicalAddress::new(0x1200_0000);
    const REGISTERS: MemoryMapping = MemoryMapping::IO_REGISTER;
    const RANGE_SIZE: usize = 224 << 20;

    check_memory(|| {
        assert_eq!(IoPool::new(IoPoolType(1)).err(), Some(svc::NOT_FOUND));
        let pool = IoPool::new(IoPoolType::PCIE_A2).unwrap();
        let again = || IoPool::new(IoPoolType::PCIE_A2);
        // There is only memory for one pool.
        assert_eq!(again().err(), Some(svc::OUT_OF_RESOURCE));

        let region = |address, size| {
            let region = IoRegion::new(&pool, address, size, REGISTERS, READ);
            region.inspect_err(|_| slab::destroy_closed())
        };
        let outside = Some(svc::INVALID_MEMORY_REGION);
        assert_eq!(
            region(PhysicalAddress::new(0x11FF_F000), SIZE).err(),
            outside
        );
        assert_eq!(region(START, RANGE_SIZE + PAGE_SIZE).err(), outside);
        assert_eq!(region(START, usize::MAX).err(), outside);
        let first = region(START + PAGE_SIZE, SIZE).unwrap();
        for (page, num_pages) in [(0, 2), (2, 1), (3, 5), (0, 9)] {
            let part = region(START + page * PAGE_SIZE, num_pages * PAGE_SIZE);
            assert_eq!(part.err(), Some(svc::BUSY));
        }
        let before = region(START, PAGE_SIZE).unwrap();
        let after = region(START + 4 * PAGE_SIZE, RANGE_SIZE - 4 * PAGE_SIZE).unwrap();
        drop((before, after, pool));
        slab::destroy_closed();
        assert_eq!(again().err(), Some(svc::OUT_OF_RESOURCE));

        // Functions exist forever, so they cannot own objects.
        let mapped = Mutex::new(Some(first));
        run(move || {
            let mapped = mapped.lock().unwrap().take().unwrap();
            let address = place(MemoryState::IO);
            let map = |size, permission| IoRegion::map(&mapped, address, size, permission);
            let error = map(SIZE, READ_WRITE);
            assert_eq!(error, Err(svc::INVALID_NEW_MEMORY_PERMISSION));
            assert_eq!(map(PAGE_SIZE, READ), Err(svc::INVALID_SIZE));
            let used = IoRegion::map(&mapped, heap(), SIZE, READ);
            assert_eq!(used, Err(svc::INVALID_CURRENT_MEMORY));
            for _ in 0..2 {
                assert_eq!(map(SIZE, READ), Ok(()));
                assert_eq!(map(SIZE, READ), Err(svc::INVALID_STATE));
                let unmap = |address, size| IoRegion::unmap(&mapped, address, size);
                assert_eq!(unmap(address, PAGE_SIZE), Err(svc::INVALID_SIZE));
                let other = address + PAGE_SIZE;
                assert_eq!(unmap(other, SIZE), Err(svc::INVALID_CURRENT_MEMORY));
                assert_eq!(unmap(address, SIZE), Ok(()));
            }
            assert_eq!(map(SIZE, READ), Ok(()));
        });
    });
}

#[test]
fn processes_keep_shared_memory_that_they_have_mapped() {
    check_memory(|| {
        let process = new_process(WITH_HEAP, &CALLS, |_| {
            let process = current::process();
            let creator = Creator {
                process_id: process.id(),
                limit: process.resource_limit(),
                placement: process.pool().into(),
            };
            let memory =
                SharedMemory::create(memory::get(), &creator, SIZE, READ_WRITE, READ).unwrap();
            let address = place(MemoryState::SHARED);
            let other = address + 2 * SIZE;
            let map =
                |address, permission| process.map_shared_memory(&memory, address, SIZE, permission);
            let error = map(address, READ);
            assert_eq!(error, Err(svc::INVALID_NEW_MEMORY_PERMISSION));
            map(address, READ_WRITE).unwrap();
            map(other, READ_WRITE).unwrap();
            assert_eq!(map(other, READ_WRITE), Err(svc::INVALID_CURRENT_MEMORY));
            write_user(address + PAGE_SIZE, [7]);
            assert_eq!(read_user(other + PAGE_SIZE), 7);

            let unmap = |address| process.unmap_shared_memory(&memory, address, SIZE);
            assert_eq!(unmap(address + SIZE), Err(svc::INVALID_CURRENT_MEMORY));
            unmap(address).unwrap();
            drop(memory);
            slab::destroy_closed();
            assert_eq!(read_user(other + PAGE_SIZE), 7);
        });
        run_to_end(&process);
    });
}

#[test]
fn lent_memory_returns_to_its_owner() {
    check_memory(|| {
        run(|| {
            let process = current::process();
            let count = || {
                let accounts = process.resource_limit().accounts();
                accounts.current(Resource::TransferMemories)
            };
            let start = heap();
            write_user(start, [5]);
            let create = |address, permission| TransferMemory::create(address, SIZE, permission);
            let end = process.page_table().region(MemoryState::NORMAL).end;
            let error = create(end - PAGE_SIZE, READ).err();
            assert_eq!(error, Some(svc::INVALID_CURRENT_MEMORY));
            let lent = create(start, MemoryPermission::NONE).unwrap();
            assert_eq!(count(), 1);
            assert!(user::read::<u32>(start).is_err());
            let error = create(start, READ).err();
            assert_eq!(error, Some(svc::INVALID_CURRENT_MEMORY));

            let address = place(MemoryState::TRANSFERED);
            let table = process.page_table();
            let none = MemoryPermission::NONE;
            lent.pages().map(table, address, SIZE, none).unwrap();
            assert_eq!(read_user(address), 5);
            write_user(address, [6]);
            lent.pages().unmap(table, address, SIZE).unwrap();
            assert!(lent.owner().is(&process));
            drop(lent);
            slab::destroy_closed();
            assert_eq!(read_user(start), 6);
            assert_eq!(count(), 0);
        });
    });
}

#[test]
fn generated_code_is_for_its_owner() {
    check_memory(|| {
        run(|| {
            let process = current::process();
            let table = process.page_table();
            let start = heap();
            write_user(start, [5]);
            let code = CodeMemory::create(start, SIZE).unwrap();
            assert!(user::read::<u32>(start).is_err());
            let writable = place(MemoryState::CODE_OUT);
            code.pages().map(table, writable, SIZE).unwrap();
            assert_eq!(read_user(writable), u32::MAX);
            write_user(writable, [9]);
            let readable = writable + 2 * SIZE;
            code.pages()
                .map_for_owner(code.owner().page_table(), readable, SIZE, false)
                .unwrap();
            assert_eq!(read_user(readable), 9);
            assert!(user::write(readable, &1_u32).is_err());
            code.pages().unmap(table, writable, SIZE).unwrap();
            code.pages()
                .unmap_from_owner(table, readable, SIZE)
                .unwrap();
            drop(code);
            slab::destroy_closed();
            assert_eq!(read_user(start), 9);
        });
    });
}

#[test]
fn signals_do_not_change_memory_that_is_only_readable() {
    check_memory(|| {
        run(|| {
            let heap = heap();
            let process = current::process();
            process
                .page_table()
                .set_memory_permission(heap, PAGE_SIZE, READ)
                .unwrap();
            let kind = SignalType::SIGNAL_AND_INCREMENT_IF_EQUAL;
            let error = address::signal(heap.get(), kind, 1, 1);
            assert_eq!(error, Err(svc::INVALID_CURRENT_MEMORY));
            let kind = ArbitrationType::DECREMENT_AND_WAIT_IF_LESS_THAN;
            let error = address::wait(heap.get(), kind, 0, Timeout::Poll);
            assert_eq!(error, Err(svc::INVALID_CURRENT_MEMORY));
            assert_eq!(read_user(heap), 0);
        });
    });
}

#[test]
fn debuggers_see_the_memory_of_a_process() {
    check_memory(|| {
        let waiter = new_process(WITH_HEAP, &CALLS, |arguments| {
            let heap = heap();
            write_user(heap + PAGE_SIZE - 4, [1, 2]);
            let permission = MemoryPermission::READ;
            let process = current::process();
            process
                .page_table()
                .set_memory_permission(heap + PAGE_SIZE, PAGE_SIZE, permission)
                .unwrap();
            drop(process);
            wait_forever(arguments);
        });
        run_process(&waiter);
        let id = waiter.id();
        run(move || {
            let target = Process::from_id(id).unwrap();
            let debug = Debug::attach(&target).unwrap();
            let buffer = heap() + 0x10;
            let source = target.page_table().region(MemoryState::NORMAL).start;
            let block = debug.query_memory(source).unwrap();
            assert_eq!((block.address, block.size), (source, PAGE_SIZE));
            assert_eq!(block.state, State::NORMAL);

            // This copy needs two memory blocks.
            debug
                .read_memory(buffer, source + PAGE_SIZE - 4, 8)
                .unwrap();
            assert_eq!([0, 4].map(|offset| read_user(buffer + offset)), [1, 2]);
            write_user(buffer, [3, 4]);
            debug.write_memory(source + 8, buffer, 8).unwrap();
            debug.read_memory(buffer + 0x100, source + 12, 4).unwrap();
            assert_eq!(read_user(buffer + 0x100), 4);
            // The first block is already written when the second one fails.
            let error = debug.write_memory(source + PAGE_SIZE - 4, buffer, 8);
            assert_eq!(error, Err(svc::INVALID_CURRENT_MEMORY));
            debug
                .read_memory(buffer, source + PAGE_SIZE - 4, 8)
                .unwrap();
            assert_eq!([0, 4].map(|offset| read_user(buffer + offset)), [3, 2]);

            let outside = ProcessAddress::new(u64::MAX - 0xFFF);
            for (to, from) in [(buffer, outside), (outside, source)] {
                let error = debug.read_memory(to, from, 8);
                assert_eq!(error, Err(svc::INVALID_CURRENT_MEMORY));
            }
            debug.terminate_process();
            let error = debug.query_memory(source).err();
            assert_eq!(error, Some(svc::PROCESS_TERMINATED));
            let error = debug.read_memory(buffer, source, 8);
            assert_eq!(error, Err(svc::PROCESS_TERMINATED));
        });
    });
}
