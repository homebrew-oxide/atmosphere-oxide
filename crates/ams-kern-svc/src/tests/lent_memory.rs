// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_kern_core::address::ProcessAddress;
use ams_kern_core::resource::Resource;
use ams_results::svc;
use ams_svc::{InfoType, MemoryState, SvcId};

use super::memory::{FREE, HEAP_SIZE, LAST_PAGE, PAGE, new_heap, read, write};
use super::*;

const NONE: u64 = 0;
const READ: u64 = 1;
const READ_WRITE: u64 = 3;
const READ_EXECUTE: u64 = 5;
const DONT_CARE: u64 = 1 << 28;

fn state_of(process: &Process, address: u64) -> MemoryState {
    let info = process.page_table().query(ProcessAddress::new(address));
    info.unwrap().user_info().state
}

fn state(address: u64) -> MemoryState {
    state_of(&current::process(), address)
}

/// Checks the errors of a call that maps an object, before it uses the object.
/// `arguments` puts a handle, an address and a size in their registers.
fn check_ranges(id: SvcId, handle: u64, arguments: impl Fn(u64, u64, u64) -> Vec<u64>) {
    let heap = new_heap();
    for (handle, address, size, error) in [
        (BAD_HANDLE, FREE + 1, 1, svc::INVALID_ADDRESS),
        (BAD_HANDLE, FREE, 1, svc::INVALID_SIZE),
        (BAD_HANDLE, FREE, 0, svc::INVALID_SIZE),
        (BAD_HANDLE, LAST_PAGE, PAGE, svc::INVALID_CURRENT_MEMORY),
        (BAD_HANDLE, PAGE, LAST_PAGE, svc::INVALID_CURRENT_MEMORY),
        (BAD_HANDLE, heap, PAGE, svc::INVALID_HANDLE),
        (THIS_PROCESS, heap, PAGE, svc::INVALID_HANDLE),
        (handle, heap, PAGE, svc::INVALID_MEMORY_REGION),
        (handle, TOO_HIGH, PAGE, svc::INVALID_MEMORY_REGION),
        (handle, FREE, 9 * PAGE, svc::INVALID_SIZE),
    ] {
        let arguments = arguments(handle, address, size);
        assert_eq!(call(id, &arguments), Err(error), "{address:#x} {size:#x}");
    }
}

#[test]
fn shared_memory_has_two_permissions() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let id = SvcId::CreateSharedMemory;
        assert_errors(
            id,
            &[
                (&[0, 0, NONE, NONE], svc::INVALID_SIZE),
                (&[0, 8 << 30, NONE, NONE], svc::INVALID_SIZE),
                (&[0, PAGE + 1, NONE, NONE], svc::INVALID_SIZE),
                (&[0, PAGE, NONE, READ], svc::INVALID_NEW_MEMORY_PERMISSION),
                (
                    &[0, PAGE, DONT_CARE, READ],
                    svc::INVALID_NEW_MEMORY_PERMISSION,
                ),
                (
                    &[0, PAGE, READ_EXECUTE, READ],
                    svc::INVALID_NEW_MEMORY_PERMISSION,
                ),
                (&[0, PAGE, READ, NONE], svc::INVALID_NEW_MEMORY_PERMISSION),
                (&[0, PAGE, READ, 1 << 5], svc::INVALID_NEW_MEMORY_PERMISSION),
                (&[0, (8 << 30) - PAGE, READ, READ], svc::LIMIT_REACHED),
            ],
        );
        let [memory, ..] = call(id, &[0, 2 * PAGE, READ_WRITE, DONT_CARE]).unwrap();
        let map = |address, size, permission| {
            let arguments = [memory, address, size, permission];
            call(SvcId::MapSharedMemory, &arguments).map(drop)
        };
        let unmap =
            |address, size| call(SvcId::UnmapSharedMemory, &[memory, address, size]).map(drop);
        check_ranges(SvcId::MapSharedMemory, memory, |handle, address, size| {
            [handle, address, size, READ_WRITE].to_vec()
        });
        check_ranges(SvcId::UnmapSharedMemory, memory, |handle, address, size| {
            [handle, address, size].to_vec()
        });
        for permission in [NONE, DONT_CARE, READ_EXECUTE] {
            let arguments = [BAD_HANDLE, FREE, PAGE, permission];
            let error = svc::INVALID_NEW_MEMORY_PERMISSION;
            assert_errors(SvcId::MapSharedMemory, &[(&arguments, error)]);
        }
        let error = map(FREE, 2 * PAGE, READ);
        assert_eq!(error, Err(svc::INVALID_NEW_MEMORY_PERMISSION));
        assert_eq!(unmap(FREE, 2 * PAGE), Err(svc::INVALID_CURRENT_MEMORY));

        // The same memory is at two places.
        map(FREE, 2 * PAGE, READ_WRITE).unwrap();
        map(FREE + 4 * PAGE, 2 * PAGE, READ_WRITE).unwrap();
        assert_eq!(state(FREE), MemoryState::SHARED);
        assert_eq!(read(FREE + 5 * PAGE), Some(0));
        assert!(write(FREE + PAGE, 9));
        assert_eq!(read(FREE + 5 * PAGE), Some(9));
        assert_eq!(
            map(FREE, 2 * PAGE, READ_WRITE),
            Err(svc::INVALID_CURRENT_MEMORY)
        );

        // It stays until nobody has it mapped.
        close(memory);
        slab::destroy_closed();
        assert_eq!(read(FREE + 5 * PAGE), Some(9));
    });
}

#[test]
fn transfer_memory_is_lent() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let id = SvcId::CreateTransferMemory;
        let heap = new_heap();
        let error = svc::INVALID_NEW_MEMORY_PERMISSION;
        assert_errors(
            id,
            &[
                (&[0, heap + 1, 1, DONT_CARE], svc::INVALID_ADDRESS),
                (&[0, heap, 1, DONT_CARE], svc::INVALID_SIZE),
                (&[0, heap, 0, DONT_CARE], svc::INVALID_SIZE),
                (
                    &[0, LAST_PAGE, PAGE, DONT_CARE],
                    svc::INVALID_CURRENT_MEMORY,
                ),
                (&[0, TOO_HIGH, PAGE, DONT_CARE], error),
                (&[0, TOO_HIGH, PAGE, READ_EXECUTE], error),
                (&[0, TOO_HIGH, PAGE, READ], svc::INVALID_CURRENT_MEMORY),
                (&[0, FREE, PAGE, READ], svc::INVALID_CURRENT_MEMORY),
            ],
        );
        let used = || {
            let process = current::process();
            let accounts = process.resource_limit().accounts();
            accounts.current(Resource::TransferMemories)
        };
        assert_eq!(used(), 0);
        write(heap + PAGE, 5);
        let [memory, ..] = call(id, &[0, heap, 2 * PAGE, READ]).unwrap();
        assert_eq!(used(), 1);
        assert!(!write(heap, 5));
        assert_eq!(read(heap + PAGE), Some(5));
        assert_errors(id, &[(&[0, heap, PAGE, READ], svc::INVALID_CURRENT_MEMORY)]);

        let (map, unmap) = (SvcId::MapTransferMemory, SvcId::UnmapTransferMemory);
        check_ranges(map, memory, |handle, address, size| {
            [handle, address, size, READ].to_vec()
        });
        check_ranges(unmap, memory, |handle, address, size| {
            [handle, address, size].to_vec()
        });
        assert_errors(
            map,
            &[
                (&[BAD_HANDLE, FREE, PAGE, READ_EXECUTE], svc::INVALID_STATE),
                (&[memory, FREE, 2 * PAGE, READ_WRITE], svc::INVALID_STATE),
            ],
        );
        call(map, &[memory, FREE, 2 * PAGE, READ]).unwrap();
        assert_eq!(state(FREE), MemoryState::SHARED_TRANSFERED);
        assert_eq!(read(FREE + PAGE), Some(5));
        assert_errors(
            map,
            &[(
                &[memory, FREE + 4 * PAGE, 2 * PAGE, READ],
                svc::INVALID_STATE,
            )],
        );
        call(unmap, &[memory, FREE, 2 * PAGE]).unwrap();
        assert_eq!(state(FREE), MemoryState::FREE);

        close(memory);
        slab::destroy_closed();
        assert!(write(heap, 5));
        assert_eq!(used(), 0);
    });
}

#[test]
fn code_memory_is_mapped_for_two_processes() {
    const MAP: u64 = 0;
    const MAP_TO_OWNER: u64 = 1;
    const UNMAP: u64 = 2;
    const UNMAP_FROM_OWNER: u64 = 3;

    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let id = SvcId::CreateCodeMemory;
        let heap = new_heap();
        assert_errors(
            id,
            &[
                (&[0, heap + 1, 1], svc::INVALID_ADDRESS),
                (&[0, heap, 1], svc::INVALID_SIZE),
                (&[0, heap, 0], svc::INVALID_SIZE),
                (&[0, LAST_PAGE, PAGE], svc::INVALID_CURRENT_MEMORY),
                (&[0, TOO_HIGH, PAGE], svc::INVALID_CURRENT_MEMORY),
                (&[0, FREE, PAGE], svc::INVALID_CURRENT_MEMORY),
            ],
        );
        let [memory, ..] = call(id, &[0, heap, 2 * PAGE]).unwrap();
        assert_eq!(read(heap), None);

        let control = SvcId::ControlCodeMemory;
        for (operation, permission) in [
            (MAP, READ_WRITE),
            (UNMAP, NONE),
            (MAP_TO_OWNER, READ_EXECUTE),
            (UNMAP_FROM_OWNER, NONE),
        ] {
            check_ranges(control, memory, |handle, address, size| {
                [handle, operation, address, size, permission].to_vec()
            });
        }
        let error = svc::INVALID_NEW_MEMORY_PERMISSION;
        let size = 2 * PAGE;
        assert_errors(
            control,
            &[
                (&[BAD_HANDLE, 4, FREE, size, NONE], svc::INVALID_HANDLE),
                (&[memory, 4, TOO_HIGH, size, NONE], svc::INVALID_ENUM_VALUE),
                // The place is checked before the permission.
                (&[memory, MAP, heap, size, READ], svc::INVALID_MEMORY_REGION),
                (&[memory, MAP, FREE, size, READ], error),
                (&[memory, MAP, FREE, size, READ_EXECUTE], error),
                (&[memory, UNMAP, FREE, size, READ_WRITE], error),
                (&[memory, MAP_TO_OWNER, FREE, size, READ_WRITE], error),
                (&[memory, MAP_TO_OWNER, FREE, size, NONE], error),
                (&[memory, UNMAP_FROM_OWNER, FREE, size, READ], error),
            ],
        );
        let (code, alias) = (FREE, FREE + 4 * PAGE);
        call(control, &[memory, MAP, alias, size, READ_WRITE]).unwrap();
        assert_errors(
            control,
            &[(&[memory, MAP, code, size, READ_WRITE], svc::INVALID_STATE)],
        );
        call(control, &[memory, MAP_TO_OWNER, code, size, READ_EXECUTE]).unwrap();
        assert_eq!(state(alias), MemoryState::CODE_OUT);
        assert_eq!(state(code), MemoryState::GENERATED_CODE);
        // Without code there are only invalid instructions.
        assert_eq!(read(code), Some(u64::MAX));
        assert!(write(alias, 3));
        assert_eq!(read(code), Some(3));
        assert!(!write(code, 3));
        call(control, &[memory, UNMAP, alias, size, NONE]).unwrap();
        call(control, &[memory, UNMAP_FROM_OWNER, code, size, NONE]).unwrap();
        close(memory);
        slab::destroy_closed();
        assert!(read(heap).is_some());
    });
}

#[test]
fn memory_has_a_hint_for_its_mapping() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let hint = |handle, subtype| {
            let which = InfoType::TRANSFER_MEMORY_HINT.0.into();
            let info = call(SvcId::GetInfo, &[0, which, handle, subtype])?;
            Ok(info[0])
        };
        assert_eq!(hint(BAD_HANDLE, 1), Err(svc::INVALID_COMBINATION));
        assert_eq!(hint(BAD_HANDLE, 0), Err(svc::INVALID_HANDLE));
        assert_eq!(hint(THIS_PROCESS, 0), Err(svc::INVALID_HANDLE));
        call(SvcId::SetHeapSize, &[0, 2 * HEAP_SIZE]).unwrap();
        let heap = new_heap();
        call(SvcId::SetHeapSize, &[0, 2 * HEAP_SIZE]).unwrap();
        for (offset, size, expected) in [
            (0x3000, PAGE, 0),
            (0x1_3000, 0xF000, 0),
            (0x1_3000, 0x1_0000, 0x3000),
            (0x1_3000, HEAP_SIZE - PAGE, 0x3000),
            (0x1_3000, HEAP_SIZE, 0x1_3000),
        ] {
            let address = heap + offset;
            let arguments = [0, address, size, NONE];
            let [memory, ..] = call(SvcId::CreateTransferMemory, &arguments).unwrap();
            assert_eq!(hint(memory, 0), Ok(expected), "{offset:#x} {size:#x}");
            close(memory);
            slab::destroy_closed();
        }
    });
}
