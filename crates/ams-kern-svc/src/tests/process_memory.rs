// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use std::iter;

use ams_common::TargetFirmware;
use ams_kern_arch::user;
use ams_kern_core::address::ProcessAddress;
use ams_results::svc;
use ams_svc::{MemoryInfo, MemoryPermission, MemoryState, SvcId};

use super::memory::{FREE, HEAP_SIZE, LAST_PAGE, PAGE, code_of, new_heap, read, write};
use super::*;

const READ: u64 = 1;
const READ_WRITE: u64 = 3;
const READ_EXECUTE: u64 = 5;

/// The first address behind all functions that can have the code of a process.
const NEW_CODE: u64 = 0x0900_0000;

/// Asks for the memory block at an address with a call for it.
fn query(id: SvcId, output: u64, arguments: &[u64]) -> MemoryInfo {
    let page_info = call(id, &[&[output, 0], arguments].concat()).unwrap()[0];
    assert_eq!(page_info, 0);
    user::read(ProcessAddress::new(output)).unwrap()
}

#[test]
fn memory_blocks_are_shown() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let heap = new_heap();
        let other = Other::new();
        let debug = add(KernelObject::Debug(Debug::attach(&other.process).unwrap()));
        let end = TOO_HIGH - size_of::<MemoryInfo>() as u64;
        assert_errors(
            SvcId::QueryMemory,
            &[
                (&[TOO_HIGH, 0, heap], svc::INVALID_POINTER),
                (&[end + 8, 0, heap], svc::INVALID_POINTER),
                (&[u64::MAX, 0, heap], svc::INVALID_POINTER),
                (&[FREE, 0, heap], svc::INVALID_POINTER),
            ],
        );
        assert_errors(
            SvcId::QueryProcessMemory,
            &[
                (&[TOO_HIGH, 0, BAD_HANDLE, heap], svc::INVALID_POINTER),
                (&[heap, 0, BAD_HANDLE, heap], svc::INVALID_HANDLE),
                (&[heap, 0, THIS_THREAD, heap], svc::INVALID_HANDLE),
                (&[heap, 0, debug, heap], svc::INVALID_HANDLE),
            ],
        );
        assert_errors(
            SvcId::QueryDebugProcessMemory,
            &[
                (&[TOO_HIGH, 0, BAD_HANDLE, heap], svc::INVALID_POINTER),
                (&[heap, 0, BAD_HANDLE, heap], svc::INVALID_HANDLE),
                (&[heap, 0, other.handle, heap], svc::INVALID_HANDLE),
            ],
        );
        let info = query(SvcId::QueryMemory, heap + 8, &[heap + 0x1234]);
        assert_eq!([info.base_address, info.size], [heap, HEAP_SIZE]);
        assert_eq!(info.state, MemoryState::NORMAL);
        assert_eq!(info.permission, MemoryPermission::READ_WRITE);
        // Addresses that no process has are a block too.
        let info = query(SvcId::QueryMemory, heap, &[u64::MAX]);
        assert_eq!(info.base_address, TOO_HIGH);
        assert_eq!(info.state, MemoryState::INACCESSIBLE);

        let own = query(SvcId::QueryProcessMemory, heap, &[THIS_PROCESS, heap]);
        assert_eq!(own.base_address, heap);
        let others = query(SvcId::QueryProcessMemory, heap, &[other.handle, heap]);
        assert_eq!(others.state, MemoryState::FREE);
        let same = query(SvcId::QueryDebugProcessMemory, heap, &[debug, heap]);
        assert_eq!(same, others);
        call(SvcId::TerminateDebugProcess, &[debug]).unwrap();
        assert_errors(
            SvcId::QueryDebugProcessMemory,
            &[
                (&[TOO_HIGH, 0, debug, heap], svc::INVALID_POINTER),
                (&[FREE, 0, debug, heap], svc::PROCESS_TERMINATED),
            ],
        );
        for handle in [debug, other.thread, other.handle] {
            close(handle);
        }
        slab::destroy_closed();
    });
}

#[test]
fn debuggers_need_debug_mode_after_a_pointer() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        kernel::set_settings(Settings::empty());
        assert_errors(
            SvcId::QueryDebugProcessMemory,
            &[
                (&[TOO_HIGH, 0, BAD_HANDLE, 0], svc::INVALID_POINTER),
                (&[FREE, 0, BAD_HANDLE, 0], svc::NOT_IMPLEMENTED),
            ],
        );
    });
}

#[test]
fn permissions_of_code_change() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let id = SvcId::SetProcessMemoryPermission;
        let write_only = MemoryPermission::WRITE.bits().into();
        let any = MemoryPermission::DONT_CARE.bits().into();
        let process = THIS_PROCESS;
        let code = code_of(&current::process());
        assert_errors(
            id,
            &[
                (&[BAD_HANDLE, code + 1, 0, write_only], svc::INVALID_ADDRESS),
                (&[BAD_HANDLE, code, 0, write_only], svc::INVALID_SIZE),
                (&[BAD_HANDLE, code, 8, write_only], svc::INVALID_SIZE),
                (
                    &[BAD_HANDLE, LAST_PAGE, PAGE, write_only],
                    svc::INVALID_CURRENT_MEMORY,
                ),
                (
                    &[BAD_HANDLE, code, PAGE, write_only],
                    svc::INVALID_NEW_MEMORY_PERMISSION,
                ),
                (
                    &[BAD_HANDLE, code, PAGE, any],
                    svc::INVALID_NEW_MEMORY_PERMISSION,
                ),
                (&[BAD_HANDLE, TOO_HIGH, PAGE, READ], svc::INVALID_HANDLE),
                (&[THIS_THREAD, code, PAGE, READ], svc::INVALID_HANDLE),
                (
                    &[process, TOO_HIGH, PAGE, READ],
                    svc::INVALID_CURRENT_MEMORY,
                ),
                (&[process, FREE, PAGE, READ], svc::INVALID_CURRENT_MEMORY),
            ],
        );
        let heap = new_heap();
        let state = || query(SvcId::QueryMemory, heap, &[code]);
        call(id, &[process, code, PAGE, READ_EXECUTE]).unwrap();
        assert_eq!(state().permission, MemoryPermission::READ_EXECUTE);
        assert_eq!(state().state, MemoryState::CODE);
        call(id, &[process, code, PAGE, READ_WRITE]).unwrap();
        assert_eq!(state().state, MemoryState::CODE_DATA);
        assert!(write(code, 1));
    });
}

#[test]
fn processes_map_the_code_of_others() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let other = Other::new();
        let code = code_of(&other.process);
        let own_code = code_of(&current::process());
        let heap = new_heap();
        for id in [SvcId::MapProcessMemory, SvcId::UnmapProcessMemory] {
            assert_errors(
                id,
                &[
                    (&[FREE + 1, BAD_HANDLE, 1, 0], svc::INVALID_ADDRESS),
                    (&[FREE, BAD_HANDLE, 1, 0], svc::INVALID_ADDRESS),
                    (&[FREE, BAD_HANDLE, code, 0], svc::INVALID_SIZE),
                    (&[FREE, BAD_HANDLE, code, 1], svc::INVALID_SIZE),
                    (
                        &[LAST_PAGE, BAD_HANDLE, code, PAGE],
                        svc::INVALID_CURRENT_MEMORY,
                    ),
                    (
                        &[FREE, BAD_HANDLE, LAST_PAGE, PAGE],
                        svc::INVALID_CURRENT_MEMORY,
                    ),
                    (&[TOO_HIGH, BAD_HANDLE, code, PAGE], svc::INVALID_HANDLE),
                    (&[FREE, THIS_PROCESS, own_code, PAGE], svc::INVALID_HANDLE),
                    (
                        &[TOO_HIGH, other.handle, TOO_HIGH, PAGE],
                        svc::INVALID_CURRENT_MEMORY,
                    ),
                    (
                        &[TOO_HIGH, other.handle, code, PAGE],
                        svc::INVALID_MEMORY_REGION,
                    ),
                    (
                        &[heap, other.handle, code, PAGE],
                        svc::INVALID_MEMORY_REGION,
                    ),
                    (
                        &[FREE, other.handle, FREE, PAGE],
                        svc::INVALID_CURRENT_MEMORY,
                    ),
                ],
            );
        }
        let arguments = [FREE, other.handle, code, PAGE];
        call(SvcId::MapProcessMemory, &arguments).unwrap();
        assert!(write(FREE + 8, 0x1234));
        call(SvcId::UnmapProcessMemory, &arguments).unwrap();
        assert_eq!(read(FREE + 8), None);
        call(SvcId::MapProcessMemory, &arguments).unwrap();
        assert_eq!(read(FREE + 8), Some(0x1234));
        call(SvcId::UnmapProcessMemory, &arguments).unwrap();
        other.end();
    });
}

#[test]
fn libraries_get_memory_of_the_heap() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let other = Other::new();
        let heap = other.process.page_table().set_heap_size(HEAP_SIZE as usize);
        let heap = heap.unwrap().get();
        for id in [SvcId::MapProcessCodeMemory, SvcId::UnmapProcessCodeMemory] {
            assert_errors(
                id,
                &[
                    (&[BAD_HANDLE, FREE + 1, 1, 0], svc::INVALID_ADDRESS),
                    (&[BAD_HANDLE, FREE, 1, 0], svc::INVALID_ADDRESS),
                    (&[BAD_HANDLE, FREE, heap, 0], svc::INVALID_SIZE),
                    (
                        &[BAD_HANDLE, LAST_PAGE, heap, PAGE],
                        svc::INVALID_CURRENT_MEMORY,
                    ),
                    (
                        &[BAD_HANDLE, FREE, LAST_PAGE, PAGE],
                        svc::INVALID_CURRENT_MEMORY,
                    ),
                    (&[BAD_HANDLE, TOO_HIGH, TOO_HIGH, PAGE], svc::INVALID_HANDLE),
                    (&[THIS_PROCESS, FREE, heap, PAGE], svc::INVALID_HANDLE),
                    (
                        &[other.handle, TOO_HIGH, TOO_HIGH, PAGE],
                        svc::INVALID_CURRENT_MEMORY,
                    ),
                    (
                        &[other.handle, TOO_HIGH, heap, PAGE],
                        svc::INVALID_MEMORY_REGION,
                    ),
                    (
                        &[other.handle, heap + PAGE, heap, PAGE],
                        svc::INVALID_MEMORY_REGION,
                    ),
                    (
                        &[other.handle, FREE, FREE + PAGE, PAGE],
                        svc::INVALID_CURRENT_MEMORY,
                    ),
                ],
            );
        }
        let state = |address| {
            let info = other
                .process
                .page_table()
                .query(ProcessAddress::new(address));
            info.unwrap().user_info().state
        };
        let arguments = [other.handle, FREE, heap, PAGE];
        call(SvcId::MapProcessCodeMemory, &arguments).unwrap();
        assert_eq!(state(FREE), MemoryState::ALIAS_CODE);
        call(SvcId::UnmapProcessCodeMemory, &arguments).unwrap();
        assert_eq!(state(FREE), MemoryState::FREE);
        other.end();
    });
}

#[test]
fn caches_forget_memory_that_is_mapped() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let id = SvcId::InvalidateProcessDataCache;
        let heap = new_heap();
        let other = Other::new();
        let others_heap = other.process.page_table().set_heap_size(HEAP_SIZE as usize);
        let others_heap = others_heap.unwrap().get();
        assert_errors(
            id,
            &[
                (&[BAD_HANDLE, TOO_HIGH, 0], svc::INVALID_SIZE),
                (&[BAD_HANDLE, TOO_HIGH, 1], svc::INVALID_HANDLE),
                (&[THIS_THREAD, heap, 1], svc::INVALID_HANDLE),
                (
                    &[THIS_PROCESS, TOO_HIGH - 1, 2],
                    svc::INVALID_CURRENT_MEMORY,
                ),
                (&[THIS_PROCESS, 8, u64::MAX], svc::INVALID_CURRENT_MEMORY),
                (&[THIS_PROCESS, FREE, 1], svc::INVALID_CURRENT_MEMORY),
                (&[other.handle, FREE, 1], svc::INVALID_CURRENT_MEMORY),
                (
                    &[other.handle, others_heap + HEAP_SIZE - 1, 2],
                    svc::INVALID_CURRENT_MEMORY,
                ),
                // What was written to code must not get lost.
                (
                    &[THIS_PROCESS, code_of(&current::process()), PAGE],
                    svc::INVALID_CURRENT_MEMORY,
                ),
            ],
        );
        call(id, &[THIS_PROCESS, heap, PAGE]).unwrap();
        call(id, &[other.handle, others_heap, HEAP_SIZE]).unwrap();
        other.end();
    });
}

#[test]
fn caches_of_all_processes_are_written_back() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let heap = new_heap();
        let other = Other::new();
        let others_heap = other.process.page_table().set_heap_size(HEAP_SIZE as usize);
        let others_heap = others_heap.unwrap().get();
        for id in [SvcId::StoreProcessDataCache, SvcId::FlushProcessDataCache] {
            assert_errors(
                id,
                &[
                    (&[BAD_HANDLE, TOO_HIGH, 0], svc::INVALID_SIZE),
                    (&[BAD_HANDLE, TOO_HIGH, 1], svc::INVALID_HANDLE),
                    (&[THIS_THREAD, heap, 1], svc::INVALID_HANDLE),
                    (
                        &[THIS_PROCESS, TOO_HIGH - 1, 2],
                        svc::INVALID_CURRENT_MEMORY,
                    ),
                    (&[THIS_PROCESS, 8, u64::MAX], svc::INVALID_CURRENT_MEMORY),
                    (&[other.handle, TOO_HIGH, 1], svc::INVALID_CURRENT_MEMORY),
                    (&[other.handle, FREE, 1], svc::INVALID_CURRENT_MEMORY),
                    (
                        &[other.handle, others_heap + HEAP_SIZE - 1, 2],
                        svc::INVALID_CURRENT_MEMORY,
                    ),
                ],
            );
            call(id, &[THIS_PROCESS, heap + 5, 3 * PAGE]).unwrap();
            call(id, &[other.handle, others_heap + 5, 3 * PAGE]).unwrap();
            call(id, &[other.handle, others_heap + HEAP_SIZE - 1, 1]).unwrap();
        }
        other.end();
    });
}

fn parameter() -> CreateProcessParameter {
    CreateProcessParameter {
        name: *b"new\0\0\0\0\0\0\0\0\0",
        program_id: PROGRAM_ID + 1,
        code_address: NEW_CODE,
        code_num_pages: 4,
        flags: BITS_64 | CreateProcessParameterFlag::POOL_PARTITION_SYSTEM,
        ..Default::default()
    }
}

/// Creates a process from memory of the current one.
fn create(memory: u64, parameter: &CreateProcessParameter, capabilities: &[u32]) -> Result<u64> {
    let words = memory + PAGE;
    user::write(ProcessAddress::new(memory), parameter).unwrap();
    for (index, word) in (0..).zip(capabilities) {
        user::write(ProcessAddress::new(words + 4 * index), word).unwrap();
    }
    let count = capabilities.len() as u64;
    Ok(call(SvcId::CreateProcess, &[0, memory, words, count])?[0])
}

#[test]
fn a_process_gets_its_code_from_another_one() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let heap = new_heap();
        let words = capabilities(&[SvcId::ExitProcess]);
        let handle = create(heap, &parameter(), &words).unwrap();
        let process: KRef<Process> = current::process().get(Handle(handle as u32)).unwrap();
        assert_eq!(process.state(), ProcessState::CREATED);
        assert_eq!(process.program().id, PROGRAM_ID + 1);
        assert!(process.resource_limit().is(kernel::system_resource_limit()));
        assert!(process.allowed_calls().contains(SvcId::ExitProcess as u32));
        assert!(
            !process
                .allowed_calls()
                .contains(SvcId::CreateProcess as u32)
        );

        let arguments = [FREE, handle, NEW_CODE, 4 * PAGE];
        call(SvcId::MapProcessMemory, &arguments).unwrap();
        assert!(write(FREE + 3 * PAGE, 0xD65F_03C0));
        call(SvcId::UnmapProcessMemory, &arguments).unwrap();
        let set = SvcId::SetProcessMemoryPermission;
        call(set, &[handle, NEW_CODE, 4 * PAGE, READ_EXECUTE]).unwrap();
        let info = query(SvcId::QueryProcessMemory, heap, &[handle, NEW_CODE]);
        assert_eq!([info.base_address, info.size], [NEW_CODE, 4 * PAGE]);
        assert_eq!(info.permission, MemoryPermission::READ_EXECUTE);

        drop(process);
        close(handle);
        slab::destroy_closed();
    });
}

#[test]
fn arguments_of_new_processes_are_checked() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let id = SvcId::CreateProcess;
        let heap = new_heap();
        user::write(ProcessAddress::new(heap), &parameter()).unwrap();
        assert_errors(
            id,
            &[
                (&[0, TOO_HIGH, 0, 0], svc::INVALID_POINTER),
                (&[0, FREE, 0, 0], svc::INVALID_POINTER),
                (&[0, heap, 0, u64::MAX], svc::INVALID_POINTER),
                (&[0, heap, TOO_HIGH, 1], svc::INVALID_POINTER),
                (&[0, heap, TOO_HIGH - 4, 2], svc::INVALID_POINTER),
                (&[0, heap, FREE, 1], svc::INVALID_POINTER),
            ],
        );
    });
}

#[test]
fn parameters_of_new_processes_are_checked() {
    use CreateProcessParameterFlag as Flag;

    const GIB_PAGES: i32 = 1 << 18;
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let heap = new_heap();
        let words = capabilities(&[]);
        let huge = BITS_64 | Flag::ADDRESS_SPACE_64_BIT_39 | Flag::POOL_PARTITION_SYSTEM;
        let sanitizer = Flag::ENABLE_ADDRESS_SANITIZER;
        let flags = |bits| Flag::from_bits_retain(bits);
        // Each case has everything wrong that the kernel looks at later.
        let bad = CreateProcessParameter {
            code_address: 1,
            code_num_pages: -1,
            system_resource_num_pages: -1,
            resource_limit: Handle(BAD_HANDLE as u32),
            ..parameter()
        };
        let aligned = CreateProcessParameter {
            code_address: 0,
            ..bad
        };
        let no_limit = CreateProcessParameter {
            resource_limit: Handle(BAD_HANDLE as u32),
            ..parameter()
        };
        let at = |code_address, code_num_pages| CreateProcessParameter {
            code_address,
            code_num_pages,
            ..no_limit
        };
        let with = |parameter: CreateProcessParameter, flags| CreateProcessParameter {
            flags,
            ..parameter
        };
        let cases = [
            (with(bad, flags(1 << 14)), svc::INVALID_ENUM_VALUE),
            (with(bad, flags(1 << 31 | 4 << 1)), svc::INVALID_ENUM_VALUE),
            (with(bad, flags(4 << 1)), svc::INVALID_COMBINATION),
            (with(bad, flags(1 << 1 | 15 << 7)), svc::INVALID_COMBINATION),
            (with(bad, flags(3 << 1 | 15 << 7)), svc::INVALID_COMBINATION),
            (with(bad, flags(1 | 5 << 1)), svc::INVALID_ENUM_VALUE),
            (with(bad, flags(1 | 7 << 1)), svc::INVALID_ENUM_VALUE),
            (with(bad, flags(1 | 4 << 7)), svc::INVALID_ENUM_VALUE),
            (bad, svc::INVALID_ADDRESS),
            (aligned, svc::INVALID_SIZE),
            (
                CreateProcessParameter {
                    code_num_pages: 0,
                    ..aligned
                },
                svc::INVALID_SIZE,
            ),
            (
                CreateProcessParameter {
                    flags: BITS_64 | sanitizer,
                    system_resource_num_pages: 1,
                    ..at(0, 0)
                },
                svc::INVALID_STATE,
            ),
            (with(at(0, 0), huge | sanitizer), svc::INVALID_STATE),
            (at(0, 1), svc::INVALID_MEMORY_REGION),
            (at(NEW_CODE, 0), svc::INVALID_MEMORY_REGION),
            (at(NEW_CODE, GIB_PAGES), svc::INVALID_MEMORY_REGION),
            (at(0x3FE0_0000, 0x201), svc::INVALID_MEMORY_REGION),
            (at(0x4000_0000, 1), svc::INVALID_MEMORY_REGION),
            (at(0xFFFF_FFFF_FFE0_0000, 0x200), svc::INVALID_MEMORY_REGION),
            (
                with(at(NEW_CODE, 8 * GIB_PAGES), huge),
                svc::INVALID_MEMORY_REGION,
            ),
            (
                CreateProcessParameter {
                    system_resource_num_pages: 8 * GIB_PAGES - 4,
                    flags: Flag::OPTIMIZE_MEMORY_ALLOCATION,
                    ..no_limit
                },
                svc::OUT_OF_MEMORY,
            ),
            (with(no_limit, Flag::OPTIMIZE_MEMORY_ALLOCATION), svc::BUSY),
            (no_limit, svc::INVALID_HANDLE),
            (
                CreateProcessParameter {
                    resource_limit: Handle::CURRENT_PROCESS,
                    ..no_limit
                },
                svc::INVALID_HANDLE,
            ),
        ];
        for (index, (parameter, error)) in cases.into_iter().enumerate() {
            let result = create(heap, &parameter, &words);
            assert_eq!(result, Err(error), "case {index}: {parameter:x?}");
        }

        // The capabilities come after the parameters and before the limit.
        const DEVICE_TREE: u32 = 3 << 11 | 0x3FF;
        const UNKNOWN_REGION: u32 = 4 << 11 | 0x3FF;
        let busy = with(no_limit, Flag::OPTIMIZE_MEMORY_ALLOCATION);
        assert_eq!(create(heap, &busy, &[DEVICE_TREE]), Err(svc::BUSY));
        let result = create(heap, &no_limit, &[DEVICE_TREE]);
        assert_eq!(result, Err(svc::OUT_OF_RANGE));
        let result = create(heap, &no_limit, &[UNKNOWN_REGION]);
        assert_eq!(result, Err(svc::NOT_FOUND));
        let result = create(heap, &parameter(), &[0]);
        assert_eq!(result, Err(svc::INVALID_ARGUMENT));
        slab::destroy_closed();

        let objects: Vec<_> = iter::from_fn(|| Process::slab().allocate()).collect();
        for parameter in [no_limit, parameter()] {
            let result = create(heap, &parameter, &words);
            assert_eq!(result, Err(svc::OUT_OF_RESOURCE));
        }
        drop(objects);
    });
}

#[test]
fn old_firmware_has_no_pool_partitions() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let heap = new_heap();
        let words = capabilities(&[]);
        let secure = CreateProcessParameterFlag::DEPRECATED_USE_SECURE_MEMORY;
        let applet = CreateProcessParameterFlag::POOL_PARTITION_APPLET;
        let system = CreateProcessParameterFlag::POOL_PARTITION_SYSTEM;
        let non_secure = CreateProcessParameterFlag::POOL_PARTITION_SYSTEM_NON_SECURE;
        let none = CreateProcessParameterFlag::empty();
        let current = kernel::target_firmware();
        for (firmware, flags, pool) in [
            (TargetFirmware::V5_0_0, none, Pool::Application),
            (TargetFirmware::V5_0_0, applet, Pool::Applet),
            (TargetFirmware::V5_0_0, system, Pool::System),
            (TargetFirmware::V5_0_0, non_secure, Pool::SystemNonSecure),
            (TargetFirmware::V4_0_0, none, Pool::Application),
            (TargetFirmware::V4_0_0, secure, Pool::System),
            (TargetFirmware::V3_0_0, secure, Pool::Application),
        ] {
            kernel::set_target_firmware(firmware);
            let parameter = CreateProcessParameter {
                flags: BITS_64 | flags,
                ..parameter()
            };
            let handle = create(heap, &parameter, &words).unwrap();
            let process: KRef<Process> = current::process().get(Handle(handle as u32)).unwrap();
            assert_eq!(process.pool(), pool, "{firmware:?} {flags:?}");
            drop(process);
            close(handle);
            slab::destroy_closed();
        }
        kernel::set_target_firmware(current);
    });
}
