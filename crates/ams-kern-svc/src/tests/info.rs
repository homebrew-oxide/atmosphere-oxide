// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_common::TargetFirmware;
use ams_results::svc;
use ams_svc::{InfoType, KernelVersion, MemoryState, SystemInfoType};

use super::*;

const ALL: u64 = u64::MAX;

fn get(which: InfoType, handle: u64, subtype: u64) -> Result<u64> {
    Ok(call(SvcId::GetInfo, &[0, which.0.into(), handle, subtype])?[0])
}

fn get_system(which: SystemInfoType, handle: u64, subtype: u64) -> Result<u64> {
    Ok(call(SvcId::GetSystemInfo, &[0, which.0.into(), handle, subtype])?[0])
}

const PROCESS_VALUES: [InfoType; 24] = [
    InfoType::CORE_MASK,
    InfoType::PRIORITY_MASK,
    InfoType::ALIAS_REGION_ADDRESS,
    InfoType::ALIAS_REGION_SIZE,
    InfoType::HEAP_REGION_ADDRESS,
    InfoType::HEAP_REGION_SIZE,
    InfoType::TOTAL_MEMORY_SIZE,
    InfoType::USED_MEMORY_SIZE,
    InfoType::ASLR_REGION_ADDRESS,
    InfoType::ASLR_REGION_SIZE,
    InfoType::STACK_REGION_ADDRESS,
    InfoType::STACK_REGION_SIZE,
    InfoType::SYSTEM_RESOURCE_SIZE_TOTAL,
    InfoType::SYSTEM_RESOURCE_SIZE_USED,
    InfoType::PROGRAM_ID,
    InfoType::USER_EXCEPTION_CONTEXT_ADDRESS,
    InfoType::TOTAL_NON_SYSTEM_MEMORY_SIZE,
    InfoType::USED_NON_SYSTEM_MEMORY_SIZE,
    InfoType::IS_APPLICATION,
    InfoType::FREE_THREAD_COUNT,
    InfoType::ALIAS_REGION_EXTRA_SIZE,
    InfoType::ADDRESS_SPACE_SIZE,
    InfoType::SHADOW_STACK_REGION_ADDRESS,
    InfoType::SHADOW_STACK_REGION_SIZE,
];

#[test]
fn values_of_a_process_need_its_handle() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let other = Other::new();
        let debug = add(KernelObject::Debug(Debug::attach(&other.process).unwrap()));
        for which in PROCESS_VALUES {
            let cases = [
                (BAD_HANDLE, 1, svc::INVALID_COMBINATION),
                (BAD_HANDLE, 0, svc::INVALID_HANDLE),
                (0, 0, svc::INVALID_HANDLE),
                (THIS_THREAD, 0, svc::INVALID_HANDLE),
                (other.thread, 0, svc::INVALID_HANDLE),
            ];
            for (handle, subtype, error) in cases {
                assert_eq!(get(which, handle, subtype), Err(error), "{which:?}");
            }
            get(which, THIS_PROCESS, 0).unwrap();
            let value = get(which, other.handle, 0).unwrap();
            assert_eq!(get(which, debug, 0), Ok(value), "{which:?}");
        }
        for which in [19, 29, 33, 35, 0x100, 65003, u32::MAX] {
            let result = get(InfoType(which), BAD_HANDLE, 1);
            assert_eq!(result, Err(svc::INVALID_ENUM_VALUE), "{which}");
        }
        close(debug);
        slab::destroy_closed();
        other.end();
    });
}

#[test]
fn values_of_a_process_are_right() {
    let kernel = Kernel::new();
    let with_resource = Start {
        flags: BITS_64 | CreateProcessParameterFlag::IS_APPLICATION,
        system_resource_num_pages: 0x40,
        ..Start::default()
    };
    kernel.run_with(with_resource, || {
        let value = |which| get(which, THIS_PROCESS, 0).unwrap();
        let process = current::process();
        let region = |state| process.page_table().region(state);
        for (start, size, state) in [
            (
                InfoType::ALIAS_REGION_ADDRESS,
                InfoType::ALIAS_REGION_SIZE,
                MemoryState::IPC,
            ),
            (
                InfoType::HEAP_REGION_ADDRESS,
                InfoType::HEAP_REGION_SIZE,
                MemoryState::NORMAL,
            ),
            (
                InfoType::ASLR_REGION_ADDRESS,
                InfoType::ASLR_REGION_SIZE,
                MemoryState::ALIAS_CODE,
            ),
            (
                InfoType::STACK_REGION_ADDRESS,
                InfoType::STACK_REGION_SIZE,
                MemoryState::STACK,
            ),
        ] {
            let region = region(state);
            assert_eq!(value(start), region.start.get());
            assert_eq!(value(size), region.size() as u64);
        }
        assert_eq!(value(InfoType::CORE_MASK), 0b1111);
        assert_eq!(value(InfoType::PRIORITY_MASK), !0xFFFF);
        assert_eq!(value(InfoType::PROGRAM_ID), PROGRAM_ID);
        assert_eq!(value(InfoType::IS_APPLICATION), 1);
        assert_eq!(value(InfoType::ADDRESS_SPACE_SIZE), 1 << 32);
        assert_eq!(value(InfoType::SYSTEM_RESOURCE_SIZE_TOTAL), 0x40_000);
        assert!(value(InfoType::SYSTEM_RESOURCE_SIZE_USED) <= 0x40_000);
        let threads = value(InfoType::FREE_THREAD_COUNT);
        let thread = new_thread(44, 0, |_| {});
        assert_eq!(value(InfoType::FREE_THREAD_COUNT), threads - 1);
        start(thread);
        join(thread);

        let used = value(InfoType::USED_MEMORY_SIZE);
        let own = value(InfoType::USED_NON_SYSTEM_MEMORY_SIZE);
        // The code and the main stack.
        assert_eq!(own, 0x5000);
        assert!(used > own);
        super::memory::new_heap();
        let grown = value(InfoType::USED_MEMORY_SIZE);
        assert_eq!(grown, used + super::memory::HEAP_SIZE);
    });
}

#[test]
fn values_without_a_process_have_no_handle() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        for which in [
            InfoType::DEBUGGER_ATTACHED,
            InfoType::RESOURCE_LIMIT,
            InfoType::IDLE_TICK_COUNT,
            InfoType::RANDOM_ENTROPY,
            InfoType::IS_SVC_PERMITTED,
            InfoType::MESOSPHERE_META,
            InfoType::MESOSPHERE_CURRENT_PROCESS,
        ] {
            let result = get(which, THIS_PROCESS, 99);
            assert_eq!(result, Err(svc::INVALID_HANDLE), "{which:?}");
            let result = get(which, 0, 99);
            assert_eq!(result, Err(svc::INVALID_COMBINATION), "{which:?}");
        }
        assert_eq!(get(InfoType::DEBUGGER_ATTACHED, 0, 0), Ok(0));

        let limit = get(InfoType::RESOURCE_LIMIT, 0, 0).unwrap();
        let object: KRef<ResourceLimit> = current::process().get(Handle(limit as u32)).unwrap();
        assert!(object.is(current::process().resource_limit()));
        close(limit);
        let process = get(InfoType::MESOSPHERE_CURRENT_PROCESS, 0, 0).unwrap();
        let object: KRef<Process> = current::process().get(Handle(process as u32)).unwrap();
        assert!(object.is(&current::process()));
        close(process);

        let entropy = *current::process().entropy();
        for (index, value) in (0..).zip(entropy) {
            assert_eq!(get(InfoType::RANDOM_ENTROPY, 0, index), Ok(value));
        }
        let result = get(InfoType::RANDOM_ENTROPY, 0, 4);
        assert_eq!(result, Err(svc::INVALID_COMBINATION));

        assert_eq!(get(InfoType::IS_SVC_PERMITTED, 0, 0x36), Ok(1));
        let version = KernelVersion::SUPPORTED.bits().into();
        let meta = |which| get(InfoType::MESOSPHERE_META, 0, which);
        assert_eq!([0, 1, 2].map(meta), [Ok(version), Ok(0), Ok(1)]);
        assert_eq!(meta(3), Err(svc::INVALID_COMBINATION));
    });
}

#[test]
fn ticks_are_counted_for_cores_and_threads() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let idle = |core| get(InfoType::IDLE_TICK_COUNT, 0, core);
        assert_eq!(idle(1), Err(svc::INVALID_COMBINATION));
        assert_eq!(idle(1 << 32), Err(svc::INVALID_COMBINATION));
        let before = idle(ALL).unwrap();
        call(SvcId::SleepThread, &[1_000_000]).unwrap();
        assert!(idle(ALL).unwrap() > before);
        assert_eq!(idle(0), idle(ALL));

        let ticks = |handle, core| get(InfoType::THREAD_TICK_COUNT, handle, core);
        assert_eq!(ticks(BAD_HANDLE, 64), Err(svc::INVALID_COMBINATION));
        assert_eq!(ticks(BAD_HANDLE, 1 << 32), Err(svc::INVALID_COMBINATION));
        assert_eq!(ticks(BAD_HANDLE, 63), Err(svc::INVALID_HANDLE));
        assert_eq!(ticks(THIS_PROCESS, ALL), Err(svc::INVALID_HANDLE));
        assert_eq!(ticks(THIS_THREAD, 1), Ok(0));
        assert_eq!(ticks(THIS_THREAD, 0), ticks(THIS_THREAD, ALL));
    });
}

#[test]
fn old_firmware_has_the_initial_processes_in_another_call() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let range = |handle, which| get(InfoType::INITIAL_PROCESS_ID_RANGE, handle, which);
        let current = kernel::target_firmware();
        kernel::set_target_firmware(TargetFirmware::V5_0_0);
        assert_eq!(range(BAD_HANDLE, 2), Err(svc::INVALID_ENUM_VALUE));
        kernel::set_target_firmware(TargetFirmware::V4_1_0);
        assert_eq!(range(BAD_HANDLE, 2), Err(svc::INVALID_HANDLE));
        assert_eq!(range(0, 2), Err(svc::INVALID_COMBINATION));
        // No process has started with this kernel.
        assert_eq!([range(0, 0), range(0, 1)], [Ok(1), Ok(0)]);
        kernel::set_target_firmware(current);
    });
}

#[test]
fn the_system_has_memory_in_four_pools() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let total = SystemInfoType::TOTAL_PHYSICAL_MEMORY_SIZE;
        let used = SystemInfoType::USED_PHYSICAL_MEMORY_SIZE;
        let range = SystemInfoType::INITIAL_PROCESS_ID_RANGE;
        for which in [total, used, range] {
            assert_eq!(get_system(which, THIS_PROCESS, 4), Err(svc::INVALID_HANDLE));
            assert_eq!(get_system(which, 0, 4), Err(svc::INVALID_COMBINATION));
            assert_eq!(get_system(which, 0, ALL), Err(svc::INVALID_COMBINATION));
        }
        let result = get_system(SystemInfoType(3), THIS_PROCESS, 4);
        assert_eq!(result, Err(svc::INVALID_ENUM_VALUE));
        for pool in 0..4 {
            assert!(get_system(used, 0, pool) <= get_system(total, 0, pool));
        }
        let system = Pool::System as u64;
        let before = get_system(used, 0, system).unwrap();
        super::memory::new_heap();
        let after = get_system(used, 0, system).unwrap();
        assert!(after >= before + super::memory::HEAP_SIZE);
        assert_eq!(
            [0, 1].map(|which| get_system(range, 0, which)),
            [Ok(1), Ok(0)]
        );
    });
}

#[test]
fn a_32_bit_process_has_the_subtype_in_two_registers() {
    let kernel = Kernel::new();
    kernel.run(BITS_32, || {
        let which = InfoType::RANDOM_ENTROPY.0.into();
        let get =
            |low, high| supervisor_call(SvcId::GetInfo as u8, [low, which, 0, high, 0, 0, 0, 0]);
        let value = current::process().entropy()[2];
        let expected = [0, value & 0xFFFF_FFFF, value >> 32];
        assert_eq!(get(2, 0)[..3], expected);
        assert_eq!(get(2, 1)[0], u64::from(svc::INVALID_COMBINATION.raw()));
    });
}
