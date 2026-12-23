// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::sync::atomic::AtomicU8;
use core::sync::atomic::Ordering::Relaxed;
use std::boxed::Box;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Once;
use std::thread_local;

use ams_kern_arch::user::simulated::{self, Access, Page};
use ams_kern_core::page_table::MemoryType;
use ams_svc::MemoryMapping;
use ams_util::KIB;

use super::lending::{content, heap, heap_byte, process_with_heap};
use super::*;
use crate::layout::region::RegionType;
use crate::memory::Settings;

const UART: PhysicalAddress = PhysicalAddress::new(0x7000_6000);
/// The layout has nothing there, so processes can have it.
const OTHER: PhysicalAddress = PhysicalAddress::new(0x1000_0000);
const READ: Permission = Permission::USER_READ;
const READ_WRITE: Permission = Permission::USER_READ_WRITE;

/// What the simulated current process has.
#[derive(Clone)]
struct Current {
    process: Rc<Process>,
    /// The registers after [`UART`].
    device: &'static [Page; 2],
}

thread_local! {
    static CURRENT: RefCell<Option<Current>> = const { RefCell::new(None) };
}

impl Current {
    fn find_page(address: u64, access: Access) -> Option<&'static Page> {
        let current = CURRENT.with_borrow(Clone::clone)?;
        let table = &current.process.table;
        let address = ProcessAddress::new(address);
        let device = || {
            let register = table.simulated_address(address, access)?;
            let offset = register.get().checked_sub(UART.get())? as usize;
            current.device.get(offset / PAGE_SIZE)
        };
        table.simulated_page(address, access).or_else(device)
    }

    fn enter(process: Process) -> Self {
        static TABLE: Once = Once::new();
        TABLE.call_once(|| simulated::set_table(Self::find_page));
        let current = Self {
            process: Rc::new(process),
            device: Box::leak(Box::new(
                [const { [const { AtomicU8::new(0) }; PAGE_SIZE] }; 2],
            )),
        };
        CURRENT.set(Some(current.clone()));
        current
    }

    fn leave(self) -> Process {
        CURRENT.set(None);
        Rc::into_inner(self.process).unwrap()
    }
}

/// Returns the only block with a state.
fn block_of(table: &Table, state: State) -> Info {
    let mut found = Vec::new();
    table.for_each_block(|block| found.extend((block.state == state).then_some(*block)));
    assert_eq!(found.len(), 1);
    found[0]
}

#[test]
fn processes_only_get_devices_that_are_for_them() {
    let _simulation = Simulation::new();
    let process = Process::new();
    let table = &process.table;
    let invalid = Err(svc::INVALID_ADDRESS);
    for (start, size) in [
        (testing::START, PAGE_SIZE),
        // The memory controller, and a range that goes into it.
        (PhysicalAddress::new(0x7001_9000), PAGE_SIZE),
        (PhysicalAddress::new(0x7001_8000), 2 * PAGE_SIZE),
        (PhysicalAddress::new((1 << 48) - 0x1000), 2 * PAGE_SIZE),
        (PhysicalAddress::new(1 << 60), PAGE_SIZE),
        (PhysicalAddress::new(u64::MAX - 0xFFF), PAGE_SIZE),
    ] {
        assert_eq!(table.map_io(start, size, READ), invalid);
    }
    table.map_io(UART, 2 * PAGE_SIZE, READ_WRITE).unwrap();
    let info = block_of(table, State::IO_REGISTER);
    assert_eq!((info.size, info.permission), (2 * PAGE_SIZE, READ_WRITE));
    assert_eq!(info.attribute, Attribute::LOCKED);
    assert_eq!(table.physical_address(info.address), Some(UART));
    {
        let _locked = table.lock();
        let entries = Entries::new(table.memory.linear(), table.process_space);
        let (cursor, _) = table.entries.find(&entries, info.address).unwrap();
        let expected = Properties {
            permission: READ_WRITE,
            memory_type: MemoryType::DeviceStrict,
            merging: Merging::empty(),
        };
        let attributes = entries.read(cursor.entry()).attributes();
        assert_eq!(attributes, expected.attributes(false));
    }
    let result = table.query_io_mapping(UART + PAGE_SIZE, PAGE_SIZE);
    assert_eq!(result, Ok(info.address + PAGE_SIZE));
    for (start, size) in [
        (UART + PAGE_SIZE, 2 * PAGE_SIZE),
        (UART - PAGE_SIZE, PAGE_SIZE),
        (UART, 0),
        (PhysicalAddress::new(u64::MAX), 2),
    ] {
        let result = table.query_io_mapping(start, size);
        assert_eq!(result, Err(svc::NOT_FOUND));
    }
    let result = table.query_static_mapping(UART, PAGE_SIZE);
    assert_eq!(result, Err(svc::NOT_FOUND));
    check_shortages(&process, || table.map_io(UART, PAGE_SIZE, READ), || {});

    // The device can use blocks of 2 MiB, but not of 4 MiB.
    let start = OTHER + 3 * MIB;
    table.map_io(start, 4 * MIB, READ).unwrap();
    let address = table.query_io_mapping(start, 4 * MIB).unwrap();
    assert!(address.is_aligned(2 * MIB));
    let mut size = 0;
    table.for_each_mapping(&table.address_space(), |_, _, part| size += part);
    assert_eq!(size, 4 * MIB + 5 * PAGE_SIZE);
    process.end();
}

#[test]
fn some_memory_can_be_mapped_by_all_processes() {
    let _simulation = Simulation::new();
    let process = Process::new();
    let table = &process.table;
    let regions = &process.memory.layout().physical_regions;
    let memory = regions.iter().rev();
    let memory = memory.clone().find(|it| it.region_type == RegionType::DRAM);
    let start = PhysicalAddress::new(memory.unwrap().start);
    let size = memory.unwrap().size();
    let trace_buffer = start + size;
    let invalid = Err(svc::INVALID_ADDRESS);
    for (start, size, permission) in [
        (UART, PAGE_SIZE, READ),
        (testing::POOL_START, PAGE_SIZE, READ),
        (start, size + PAGE_SIZE, READ),
        (trace_buffer, PAGE_SIZE, READ_WRITE),
        (PhysicalAddress::new(u64::MAX - 0xFFF), PAGE_SIZE, READ),
    ] {
        assert_eq!(table.map_static(start, size, permission), invalid);
    }
    let too_large = table.region(MemoryState::STATIC).size();
    let nothing = PhysicalAddress::new(1 << 40);
    let result = table.map_io(nothing, too_large, READ);
    assert_eq!(result, Err(svc::OUT_OF_MEMORY));

    table.map_static(start, size, READ_WRITE).unwrap();
    let info = block_of(table, State::STATIC);
    assert_eq!((info.size, info.attribute), (size, Attribute::empty()));
    let result = table.query_static_mapping(start + PAGE_SIZE, PAGE_SIZE);
    assert_eq!(result, Ok(info.address + PAGE_SIZE));
    check_permissions(table, &Region::new(info.address, size));

    let buffer = RegionType::KERNEL_TRACE_BUFFER;
    let missing = Err(svc::OUT_OF_RANGE);
    assert_eq!(table.map_region(buffer, READ_WRITE), missing);
    assert_eq!(table.map_region(RegionType::DEVICE_TREE, READ), missing);
    check_shortages(&process, || table.map_region(buffer, READ), || {});
    let address = table.query_static_mapping(trace_buffer, testing::TRACE_BUFFER_SIZE);
    let address = address.unwrap();
    // It is as large as a contiguous block.
    assert!(address.is_aligned(64 * KIB));
    table.unmap(address, 16, State::STATIC).unwrap();
    process.end();
}

#[test]
fn parts_of_devices_can_be_unmapped() {
    let _simulation = Simulation::new();
    let current = Current::enter(Process::new());
    let process = &*current.process;
    let table = &process.table;
    let address = table.region(MemoryState::IO).start + 7 * PAGE_SIZE;
    let size = 40 * PAGE_SIZE;
    let permission = MemoryPermission::READ_WRITE;
    for mapping in [
        MemoryMapping::IO_REGISTER,
        MemoryMapping::UNCACHED,
        MemoryMapping::MEMORY,
    ] {
        let map = || table.map_io_region(address, OTHER, size, mapping, permission);
        let unmap =
            |address, physical, size| table.unmap_io_region(address, physical, size, mapping);
        map().unwrap();
        assert_eq!(map(), Err(svc::INVALID_CURRENT_MEMORY));
        let state = if mapping == MemoryMapping::MEMORY {
            State::IO_MEMORY
        } else {
            State::IO_REGISTER
        };
        let info = table.query(address).unwrap();
        assert_eq!((info.address, info.size), (address, size));
        assert_eq!((info.state, info.attribute), (state, Attribute::LOCKED));

        let result = unmap(address, OTHER + PAGE_SIZE, size);
        assert_eq!(result, Err(svc::INVALID_MEMORY_REGION));
        let result = unmap(address, OTHER, size + PAGE_SIZE);
        assert_eq!(result, Err(svc::INVALID_CURRENT_MEMORY));
        let other = if state == State::IO_MEMORY {
            MemoryMapping::IO_REGISTER
        } else {
            MemoryMapping::MEMORY
        };
        let result = table.unmap_io_region(address, OTHER, size, other);
        assert_eq!(result, Err(svc::INVALID_CURRENT_MEMORY));
        unmap(address, OTHER, size).unwrap();
        assert_eq!(table.query(address).unwrap().state, State::FREE);
        check_shortages(process, map, || unmap(address, OTHER, size).unwrap());
    }
    current.leave().end();
}

#[test]
fn debuggers_can_access_code() {
    let _simulation = Simulation::new();
    let memory = testing::memory();
    memory.set_settings(Settings {
        is_debug_mode: true,
        ..*memory.settings()
    });
    let size = 4 * PAGE_SIZE;
    let target = process_with_heap(memory, 0, size);
    let current = Current::enter(process_with_heap(memory, 1, size));
    let debugger = &current.process;
    let (from, buffer) = (heap(&target), heap(debugger));
    let code = |index: usize| CODE + index * PAGE_SIZE;
    for (index, permission) in [
        (0, Permission::USER_READ_EXECUTE | Permission::KERNEL_READ),
        (1, Permission::USER_EXECUTE | Permission::KERNEL_READ),
        (2, Permission::NOT_MAPPED | Permission::KERNEL_READ),
    ] {
        target
            .table
            .map_new_at(code(index), 1, State::CODE, permission)
            .unwrap();
    }
    let read = |from, size, is_production| {
        target
            .table
            .read_for_debugger(buffer + 5, from, size, is_production)
    };
    let write = |to, size| target.table.write_for_debugger(to, buffer + 1, size);
    let error = Err(svc::INVALID_CURRENT_MEMORY);

    read(from + 0xF01, 0x1234, true).unwrap();
    let expected = (0xF01..0xF01 + 0x1234).map(heap_byte);
    assert!(
        content(&debugger.table, buffer + 5, 0x1234)
            .into_iter()
            .eq(expected)
    );
    write(from + 0xF01, 0x1234).unwrap();
    let written = content(&debugger.table, buffer + 1, 0x1234);
    assert_eq!(content(&target.table, from + 0xF01, 0x1234), written);

    // The process itself can only execute the second page.
    write(code(0) + 1, PAGE_SIZE).unwrap();
    let written = content(&debugger.table, buffer + 1, PAGE_SIZE);
    assert_eq!(content(&target.table, code(0) + 1, PAGE_SIZE), written);
    assert_eq!(read(code(0), PAGE_SIZE + 1, false), Ok(()));
    assert_eq!(read(code(0), PAGE_SIZE, true), Ok(()));
    assert_eq!(read(code(1), PAGE_SIZE, true), error);
    assert_eq!(read(code(2), 1, false), error);
    assert_eq!(write(code(2), 1), error);
    // The heap is not for debuggers when the process cannot write it.
    let permission = MemoryPermission::READ;
    target
        .table
        .set_memory_permission(from, PAGE_SIZE, permission)
        .unwrap();
    assert_eq!(read(from, 1, true), Ok(()));
    assert_eq!(write(from, 1), error);

    let result = target
        .table
        .read_for_debugger(buffer + size - 1, from, 2, true);
    assert_eq!(result, Err(svc::INVALID_POINTER));
    let result = target
        .table
        .write_for_debugger(from + PAGE_SIZE, buffer + size - 1, 2);
    assert_eq!(result, error);
    Process::end_all([target, current.leave()]);
}

#[test]
fn debuggers_can_access_registers() {
    let _simulation = Simulation::new();
    let memory = testing::memory();
    let target = Process::with(memory, 0, Flags::ENABLE_ASLR, MIB);
    let current = Current::enter(process_with_heap(memory, 1, PAGE_SIZE));
    let debugger = &current.process;
    let buffer = heap(debugger);
    let address = target.table.region(MemoryState::IO).start;
    let other = address + 16 * PAGE_SIZE;
    for (address, permission) in [
        (address, MemoryPermission::READ_WRITE),
        (other, MemoryPermission::READ),
    ] {
        let mapping = MemoryMapping::IO_REGISTER;
        target
            .table
            .map_io_region(address, UART, 2 * PAGE_SIZE, mapping, permission)
            .unwrap();
    }
    let state = State::IO_REGISTER;
    let read = |to, from, size| {
        target
            .table
            .read_io_for_debugger(&debugger.table, to, from, size, state)
    };
    let write = |to, from, size| {
        target
            .table
            .write_io_for_debugger(&debugger.table, to, from, size, state)
    };
    let before = Snapshot::new(debugger);
    // The range goes over the end of a page.
    let start = PAGE_SIZE - 6;
    write(address + start, buffer, 12).unwrap();
    let registers = current.device.iter().flatten();
    let registers: Vec<_> = registers.map(|byte| byte.load(Relaxed)).collect();
    assert!(
        registers[start..start + 12]
            .iter()
            .copied()
            .eq((0..12).map(heap_byte))
    );
    read(buffer + 0x100, other + start, 12).unwrap();
    let copy = content(&debugger.table, buffer + 0x100, 12);
    assert_eq!(copy, registers[start..start + 12]);

    let error = Err(svc::INVALID_CURRENT_MEMORY);
    assert_eq!(write(other, buffer, 4), error);
    assert_eq!(read(buffer, address + PAGE_SIZE, 2 * PAGE_SIZE), error);
    let result =
        target
            .table
            .read_io_for_debugger(&debugger.table, buffer, address, 4, State::IO_MEMORY);
    assert_eq!(result, error);
    let result = read(buffer + PAGE_SIZE, address, 4);
    assert_eq!(result, Err(svc::INVALID_POINTER));
    assert_eq!(Snapshot::new(debugger), before);
    check_shortages(debugger, || read(buffer, address, 4), || {});
    Process::end_all([target, current.leave()]);
}

#[test]
fn caches_are_only_dropped_for_writable_memory() {
    let _simulation = Simulation::new();
    let size = 4 * PAGE_SIZE;
    let current = Current::enter(process_with_heap(testing::memory(), 0, size));
    let table = &current.process.table;
    let heap = heap(&current.process);
    table.invalidate_cache(heap + 3, size - 3).unwrap();
    table.invalidate_current_cache(heap + 3, size - 3).unwrap();
    assert!(
        content(table, heap, size)
            .into_iter()
            .eq((0..size).map(heap_byte))
    );

    let uncached = Attribute::UNCACHED;
    table
        .set_memory_attribute(heap, PAGE_SIZE, uncached, uncached)
        .unwrap();
    let permission = MemoryPermission::READ;
    table
        .set_memory_permission(heap + 2 * PAGE_SIZE, PAGE_SIZE, permission)
        .unwrap();
    let error = Err(svc::INVALID_CURRENT_MEMORY);
    for (index, result) in [(0, error), (1, Ok(())), (2, error), (4, error)] {
        let address = heap + index * PAGE_SIZE;
        assert_eq!(table.invalidate_cache(address, PAGE_SIZE), result);
        let current = table.invalidate_current_cache(address, PAGE_SIZE);
        assert_eq!(current, result);
    }
    current.leave().end();
}

#[test]
fn devices_only_get_code_of_old_processes() {
    let _simulation = Simulation::new();
    let mut process = Process::new();
    let permission = Permission::USER_READ_EXECUTE | Permission::KERNEL_READ;
    process
        .table
        .map_new_at(CODE, 1, State::CODE, permission)
        .unwrap();
    let read = MemoryPermission::READ;
    let share = |table: &Table| table.share_with_device(CODE, PAGE_SIZE, read, true, true);
    let result = share(&process.table);
    assert_eq!(result, Err(svc::INVALID_CURRENT_MEMORY));
    process.table.share_code_with_devices();
    assert_eq!(share(&process.table), Ok(false));
    process.table.unshare_with_device(CODE, PAGE_SIZE).unwrap();
    process.end();
}
