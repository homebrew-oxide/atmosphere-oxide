// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_common::TargetFirmware;
use ams_kern_arch::user;
use ams_kern_core::address::{PhysicalAddress, ProcessAddress};
use ams_kern_core::memory::Permission;
use ams_kern_memory::layout::region::RegionType;
use ams_results::svc;
use ams_svc::{MemoryAttribute, MemoryInfo, MemoryPermission, MemoryState, SvcId};

use super::*;

pub(super) const PAGE: u64 = 0x1000;
/// The last page of all addresses, whose end is zero again.
pub(super) const LAST_PAGE: u64 = PAGE.wrapping_neg();
pub(super) const HEAP_SIZE: u64 = 0x20_0000;
/// Where nothing is in the region for stacks and code.
pub(super) const FREE: u64 = 0x1000_0000;

const NONE: u64 = 0;
const READ: u64 = 1;
const READ_WRITE: u64 = 3;

pub(super) fn new_heap() -> u64 {
    call(SvcId::SetHeapSize, &[0, HEAP_SIZE]).unwrap()[0]
}

pub(super) fn region(state: MemoryState) -> u64 {
    current::process().page_table().region(state).start.get()
}

pub(super) fn write(address: u64, value: u64) -> bool {
    user::write(ProcessAddress::new(address), &value).is_ok()
}

pub(super) fn read(address: u64) -> Option<u64> {
    user::read(ProcessAddress::new(address)).ok()
}

/// Returns where a process has its code.
pub(super) fn code_of(process: &Process) -> u64 {
    let mut address = 0;
    loop {
        let info = process.page_table().query(ProcessAddress::new(address));
        let info = info.unwrap().user_info();
        if info.state == MemoryState::CODE {
            return address;
        }
        address = info.base_address + info.size;
    }
}

/// Returns the memory block at an address.
fn query(address: u64) -> MemoryInfo {
    current::process()
        .page_table()
        .query(ProcessAddress::new(address))
        .unwrap()
        .user_info()
}

#[test]
fn heaps_grow_and_shrink() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let id = SvcId::SetHeapSize;
        assert_errors(
            id,
            &[
                (&[0, 1], svc::INVALID_SIZE),
                (&[0, HEAP_SIZE + PAGE], svc::INVALID_SIZE),
                (&[0, 8 << 30], svc::INVALID_SIZE),
                (&[0, HEAP_SIZE.wrapping_neg()], svc::INVALID_SIZE),
                // This is more than the region has.
                (&[0, (8 << 30) - HEAP_SIZE], svc::OUT_OF_MEMORY),
            ],
        );
        let heap = new_heap();
        assert_eq!(heap, region(MemoryState::NORMAL));
        assert!(write(heap + HEAP_SIZE - 8, 7));
        assert!(!write(heap + HEAP_SIZE, 7));
        assert_eq!(call(id, &[0, 2 * HEAP_SIZE]).unwrap()[0], heap);
        assert_eq!(read(heap + HEAP_SIZE - 8), Some(7));
        assert_eq!(read(heap + HEAP_SIZE), Some(0));
        call(id, &[0, 0]).unwrap();
        assert_eq!(read(heap), None);
    });
}

#[test]
fn heaps_of_32_bit_processes_have_the_size_in_the_second_register() {
    let kernel = Kernel::new();
    kernel.run(BITS_32, || {
        let registers = supervisor_call(SvcId::SetHeapSize as u8, [0, HEAP_SIZE, 0, 0, 0, 0, 0, 0]);
        assert_eq!(registers[..2], [0, region(MemoryState::NORMAL)]);
    });
}

#[test]
fn permissions_of_memory_change() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let id = SvcId::SetMemoryPermission;
        let heap = new_heap();
        let execute = MemoryPermission::EXECUTE.bits().into();
        let read_execute = MemoryPermission::READ_EXECUTE.bits().into();
        let write_only = MemoryPermission::WRITE.bits().into();
        let any = MemoryPermission::DONT_CARE.bits().into();
        assert_errors(
            id,
            &[
                (&[heap + 1, 0, write_only], svc::INVALID_ADDRESS),
                (&[heap, 0, write_only], svc::INVALID_SIZE),
                (&[LAST_PAGE, PAGE + 1, write_only], svc::INVALID_SIZE),
                (&[LAST_PAGE, PAGE, write_only], svc::INVALID_CURRENT_MEMORY),
                (&[heap, LAST_PAGE, write_only], svc::INVALID_CURRENT_MEMORY),
                (
                    &[TOO_HIGH, PAGE, write_only],
                    svc::INVALID_NEW_MEMORY_PERMISSION,
                ),
                (&[heap, PAGE, execute], svc::INVALID_NEW_MEMORY_PERMISSION),
                (
                    &[heap, PAGE, read_execute],
                    svc::INVALID_NEW_MEMORY_PERMISSION,
                ),
                (&[heap, PAGE, any], svc::INVALID_NEW_MEMORY_PERMISSION),
                (&[TOO_HIGH, PAGE, READ], svc::INVALID_CURRENT_MEMORY),
                (
                    &[TOO_HIGH - PAGE, 2 * PAGE, READ],
                    svc::INVALID_CURRENT_MEMORY,
                ),
                (&[FREE, PAGE, READ], svc::INVALID_CURRENT_MEMORY),
                (
                    &[heap + HEAP_SIZE - PAGE, 2 * PAGE, READ],
                    svc::INVALID_CURRENT_MEMORY,
                ),
            ],
        );
        call(id, &[heap, PAGE, READ]).unwrap();
        assert!(!write(heap, 1));
        assert_eq!(read(heap), Some(0));
        assert!(write(heap + PAGE, 1));
        call(id, &[heap, PAGE, NONE]).unwrap();
        assert_eq!(read(heap), None);
        call(id, &[heap, PAGE, READ_WRITE]).unwrap();
        assert!(write(heap, 1));
    });
}

#[test]
fn attributes_of_memory_change() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let id = SvcId::SetMemoryAttribute;
        let heap = new_heap();
        let uncached = MemoryAttribute::UNCACHED.bits().into();
        let locked = MemoryAttribute::PERMISSION_LOCKED.bits().into();
        let shared = MemoryAttribute::DEVICE_SHARED.bits().into();
        assert_errors(
            id,
            &[
                (&[heap + 1, 0, 0, uncached], svc::INVALID_ADDRESS),
                (&[heap, 0, 0, uncached], svc::INVALID_SIZE),
                (&[heap, 1, 0, uncached], svc::INVALID_SIZE),
                (&[LAST_PAGE, PAGE, 0, uncached], svc::INVALID_CURRENT_MEMORY),
                (&[TOO_HIGH, PAGE, 0, uncached], svc::INVALID_COMBINATION),
                (&[heap, PAGE, shared, 0], svc::INVALID_COMBINATION),
                (&[heap, PAGE, shared, shared], svc::INVALID_COMBINATION),
                (&[heap, PAGE, 1 << 31, 0], svc::INVALID_COMBINATION),
                (&[heap, PAGE, 0x100, 0x100], svc::INVALID_COMBINATION),
                (&[heap, PAGE, locked, 0], svc::INVALID_COMBINATION),
                (&[TOO_HIGH, PAGE, uncached, 0], svc::INVALID_CURRENT_MEMORY),
                (
                    &[FREE, PAGE, uncached, uncached],
                    svc::INVALID_CURRENT_MEMORY,
                ),
            ],
        );
        call(id, &[heap, PAGE, uncached, uncached]).unwrap();
        assert_eq!(query(heap).attribute, MemoryAttribute::UNCACHED);
        call(id, &[heap, PAGE, uncached, 0]).unwrap();
        assert_eq!(query(heap).attribute, MemoryAttribute::empty());

        // Only the data of a program can be locked.
        let result = call(id, &[heap, PAGE, locked, locked]);
        assert_eq!(result, Err(svc::INVALID_CURRENT_MEMORY));
        let set_code = SvcId::SetProcessMemoryPermission;
        let code = code_of(&current::process());
        call(set_code, &[THIS_PROCESS, code, PAGE, READ_WRITE]).unwrap();
        call(SvcId::SetMemoryPermission, &[code, PAGE, READ]).unwrap();
        call(id, &[code, PAGE, locked, locked]).unwrap();
        assert_eq!(query(code).attribute, MemoryAttribute::PERMISSION_LOCKED);
        let result = call(SvcId::SetMemoryPermission, &[code, PAGE, READ_WRITE]);
        assert_eq!(result, Err(svc::INVALID_CURRENT_MEMORY));
    });
}

#[test]
fn stacks_move_memory_out_of_the_heap() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let heap = new_heap();
        for id in [SvcId::MapMemory, SvcId::UnmapMemory] {
            assert_errors(
                id,
                &[
                    (&[FREE + 1, heap + 1, 0], svc::INVALID_ADDRESS),
                    (&[FREE, heap + 1, 0], svc::INVALID_ADDRESS),
                    (&[FREE, heap, 0], svc::INVALID_SIZE),
                    (&[FREE, heap, PAGE + 1], svc::INVALID_SIZE),
                    (&[LAST_PAGE, heap, PAGE], svc::INVALID_CURRENT_MEMORY),
                    (&[FREE, LAST_PAGE, PAGE], svc::INVALID_CURRENT_MEMORY),
                    (&[TOO_HIGH, TOO_HIGH, PAGE], svc::INVALID_CURRENT_MEMORY),
                    (&[TOO_HIGH, heap, PAGE], svc::INVALID_MEMORY_REGION),
                    (&[heap + PAGE, heap, PAGE], svc::INVALID_MEMORY_REGION),
                    (&[FREE, FREE + PAGE, PAGE], svc::INVALID_CURRENT_MEMORY),
                ],
            );
        }
        assert!(write(heap, 9));
        call(SvcId::MapMemory, &[FREE, heap, PAGE]).unwrap();
        assert_eq!([read(heap), read(FREE)], [None, Some(9)]);
        assert_eq!(query(FREE).state, MemoryState::STACK);
        let result = call(SvcId::MapMemory, &[FREE, heap + PAGE, PAGE]);
        assert_eq!(result, Err(svc::INVALID_CURRENT_MEMORY));
        assert!(write(FREE, 10));
        call(SvcId::UnmapMemory, &[FREE, heap, PAGE]).unwrap();
        assert_eq!([read(heap), read(FREE)], [Some(10), None]);
    });
}

#[test]
fn processes_with_memory_for_their_page_table_can_map_physical_memory() {
    let kernel = Kernel::new();
    let start = Start {
        system_resource_num_pages: 0x40,
        ..Start::default()
    };
    kernel.run_with(start, || {
        let alias = region(MemoryState::IPC);
        let heap = region(MemoryState::NORMAL);
        for id in [SvcId::MapPhysicalMemory, SvcId::UnmapPhysicalMemory] {
            assert_errors(
                id,
                &[
                    (&[alias + 1, 0], svc::INVALID_ADDRESS),
                    (&[alias, 0], svc::INVALID_SIZE),
                    (&[alias, PAGE + 8], svc::INVALID_SIZE),
                    (&[LAST_PAGE, PAGE], svc::INVALID_MEMORY_REGION),
                    (&[alias, LAST_PAGE], svc::INVALID_MEMORY_REGION),
                    (&[heap, PAGE], svc::INVALID_MEMORY_REGION),
                    (&[alias - PAGE, 2 * PAGE], svc::INVALID_MEMORY_REGION),
                    (&[TOO_HIGH, PAGE], svc::INVALID_MEMORY_REGION),
                ],
            );
        }
        call(SvcId::MapPhysicalMemory, &[alias, 2 * PAGE]).unwrap();
        assert!(write(alias + PAGE, 5));
        // What is there already stays.
        call(SvcId::MapPhysicalMemory, &[alias, 4 * PAGE]).unwrap();
        assert_eq!(read(alias + PAGE), Some(5));
        call(SvcId::UnmapPhysicalMemory, &[alias, 4 * PAGE]).unwrap();
        assert_eq!(read(alias + PAGE), None);
    });
}

#[test]
fn physical_memory_needs_memory_for_the_page_table() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let alias = region(MemoryState::IPC);
        for id in [SvcId::MapPhysicalMemory, SvcId::UnmapPhysicalMemory] {
            assert_errors(
                id,
                &[
                    (&[LAST_PAGE, PAGE], svc::INVALID_MEMORY_REGION),
                    (&[TOO_HIGH, PAGE], svc::INVALID_STATE),
                    (&[alias, PAGE], svc::INVALID_STATE),
                ],
            );
        }
    });
}

#[test]
fn unsafe_memory_has_a_limit() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let map = SvcId::MapPhysicalMemoryUnsafe;
        let unmap = SvcId::UnmapPhysicalMemoryUnsafe;
        let set_limit = SvcId::SetUnsafeLimit;
        let heap = region(MemoryState::NORMAL);
        let pool_size = ams_kern::memory::get()
            .manager()
            .pool_size(Pool::Application) as u64;
        for id in [map, unmap] {
            assert_errors(
                id,
                &[
                    (&[FREE + 1, 0], svc::INVALID_ADDRESS),
                    (&[FREE, 0], svc::INVALID_SIZE),
                    (&[FREE, 1], svc::INVALID_SIZE),
                    (&[LAST_PAGE, PAGE], svc::INVALID_CURRENT_MEMORY),
                    (&[heap, PAGE], svc::INVALID_MEMORY_REGION),
                    (&[TOO_HIGH, PAGE], svc::INVALID_MEMORY_REGION),
                ],
            );
        }
        assert_errors(
            set_limit,
            &[
                (&[1], svc::INVALID_SIZE),
                (&[pool_size + 1], svc::INVALID_SIZE),
                (&[pool_size + PAGE], svc::OUT_OF_RANGE),
            ],
        );
        call(set_limit, &[PAGE]).unwrap();
        assert_eq!(call(map, &[FREE, 2 * PAGE]), Err(svc::LIMIT_REACHED));
        call(map, &[FREE, PAGE]).unwrap();
        assert!(write(FREE, 1));
        assert_eq!(call(set_limit, &[0]), Err(svc::LIMIT_REACHED));
        call(unmap, &[FREE, PAGE]).unwrap();
        call(set_limit, &[0]).unwrap();
    });
}

#[test]
fn applications_cannot_map_unsafe_memory() {
    let kernel = Kernel::new();
    let start = Start {
        pool: Pool::Application,
        ..Start::default()
    };
    kernel.run_with(start, || {
        assert_errors(
            SvcId::MapPhysicalMemoryUnsafe,
            &[
                (&[TOO_HIGH, PAGE], svc::INVALID_MEMORY_REGION),
                (&[FREE, PAGE], svc::INVALID_MEMORY_POOL),
            ],
        );
        let result = call(SvcId::UnmapPhysicalMemoryUnsafe, &[FREE, PAGE]);
        assert_eq!(result, Err(svc::INVALID_CURRENT_MEMORY));
    });
}

#[test]
fn insecure_memory_checks_its_size_first() {
    let kernel = Kernel::new();
    ams_kern::memory::get().set_insecure_limit(kernel::system_resource_limit().clone());
    kernel.run(BITS_64, || {
        let map = SvcId::MapInsecurePhysicalMemory;
        let unmap = SvcId::UnmapInsecurePhysicalMemory;
        let heap = region(MemoryState::NORMAL);
        for id in [map, unmap] {
            assert_errors(
                id,
                &[
                    (&[FREE + 1, 0], svc::INVALID_SIZE),
                    (&[FREE + 1, 1], svc::INVALID_SIZE),
                    (&[FREE + 1, PAGE], svc::INVALID_ADDRESS),
                    (&[LAST_PAGE, PAGE], svc::INVALID_CURRENT_MEMORY),
                    (&[heap, PAGE], svc::INVALID_MEMORY_REGION),
                    (&[TOO_HIGH, PAGE], svc::INVALID_MEMORY_REGION),
                ],
            );
        }
        call(map, &[FREE, PAGE]).unwrap();
        assert_eq!(query(FREE).state, MemoryState::INSECURE);
        assert!(write(FREE, 1));
        call(unmap, &[FREE, PAGE]).unwrap();
        assert_eq!(read(FREE), None);
    });
}

#[test]
fn addresses_have_physical_memory() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let id = SvcId::QueryPhysicalAddress;
        let heap = new_heap();
        assert_errors(
            id,
            &[
                (&[0, TOO_HIGH], svc::INVALID_CURRENT_MEMORY),
                (&[0, u64::MAX], svc::INVALID_CURRENT_MEMORY),
                (&[0, FREE], svc::INVALID_CURRENT_MEMORY),
            ],
        );
        let [physical, start, size, ..] = call(id, &[0, heap + 0x1234]).unwrap();
        assert!((start..start + size).contains(&(heap + 0x1234)));
        assert!(physical >= 0x8000_0000);
    });
}

/// Registers that a process can have.
const DEVICE: u64 = 0x7000_0000;

/// Maps registers and the trace buffer of the kernel, and returns where this is.
fn new_mappings() -> [u64; 4] {
    let process = current::process();
    let table = process.page_table();
    let physical = PhysicalAddress::new(DEVICE);
    table
        .map_io(physical, 2 * PAGE as usize, Permission::USER_READ_WRITE)
        .unwrap();
    table
        .map_region(RegionType::KERNEL_TRACE_BUFFER, Permission::USER_READ)
        .unwrap();
    let mut found = [0; 4];
    let mut address = 0;
    while address < TOO_HIGH {
        let info = query(address);
        match info.state {
            MemoryState::IO => found[..2].copy_from_slice(&[info.base_address, info.size]),
            MemoryState::STATIC => found[2..].copy_from_slice(&[info.base_address, info.size]),
            _ => {}
        }
        address = info.base_address + info.size;
    }
    found
}

#[test]
fn processes_find_their_devices() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let id = SvcId::QueryMemoryMapping;
        let [device, device_size, buffer, buffer_size] = new_mappings();
        assert_eq!(device_size, 2 * PAGE);
        assert_errors(
            id,
            &[
                (&[0, 0, DEVICE, 0], svc::INVALID_SIZE),
                (&[0, 0, LAST_PAGE, 0], svc::INVALID_SIZE),
                (&[0, 0, LAST_PAGE, 2 * PAGE], svc::NOT_FOUND),
                (&[0, 0, DEVICE, 2 * PAGE + 1], svc::NOT_FOUND),
                (&[0, 0, DEVICE - PAGE, PAGE], svc::NOT_FOUND),
                (&[0, 0, 0, PAGE], svc::NOT_FOUND),
                // Kinds of memory do not need a size, but these have no memory.
                (&[0, 0, 2, 0], svc::NOT_FOUND),
                (&[0, 0, 3, 0], svc::NOT_FOUND),
                (&[0, 0, 4, 0], svc::NOT_FOUND),
                (&[0, 0, PAGE - 1, PAGE], svc::NOT_FOUND),
                (&[0, 0, DEVICE + 8, 0], svc::NOT_FOUND),
                (&[0, 0, DEVICE + 8, 8], svc::NOT_FOUND),
            ],
        );
        let find = |physical, size| {
            let found = call(id, &[0, 0, physical, size]).unwrap();
            [found[0], found[1]]
        };
        assert_eq!(find(DEVICE, 1), [device, 1]);
        assert_eq!(find(DEVICE + PAGE, PAGE), [device + PAGE, PAGE]);
        assert_eq!(find(1, 0), [buffer, buffer_size]);
        let physical = call(SvcId::QueryPhysicalAddress, &[0, buffer]).unwrap()[0];
        assert_eq!(find(physical, buffer_size), [buffer, buffer_size]);
    });
}

#[test]
fn old_firmware_finds_parts_of_devices() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let id = SvcId::QueryMemoryMapping;
        let [device, ..] = new_mappings();
        let firmware = kernel::target_firmware();
        kernel::set_target_firmware(TargetFirmware::V9_2_0);
        assert_errors(
            id,
            &[
                (&[0, DEVICE, 0], svc::INVALID_SIZE),
                (&[0, DEVICE + 8, 8], svc::NOT_FOUND),
            ],
        );
        assert_eq!(call(id, &[0, DEVICE, 8]).unwrap()[..2], [device, 0]);
        kernel::set_target_firmware(TargetFirmware::V7_0_1);
        assert_errors(
            id,
            &[
                (&[0, DEVICE, 0], svc::INVALID_SIZE),
                (&[0, DEVICE + 8, 2 * PAGE - 7], svc::NOT_FOUND),
                (&[0, DEVICE - 8, 8], svc::NOT_FOUND),
                (&[0, 4, 8], svc::NOT_FOUND),
            ],
        );
        for size in [0, 2 * PAGE - 8] {
            let found = call(id, &[0, DEVICE + 8, size]).unwrap()[0];
            assert_eq!(found, device + 8);
        }
        kernel::set_target_firmware(firmware);
    });
}
