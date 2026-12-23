// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering::Relaxed;

use ams_kern_arch::user;
use ams_results::svc;
use ams_svc::aarch64::ThreadContext;
use ams_svc::{SvcId, ThreadActivity};

use super::*;

const USE_PROCESS_VALUE: u64 = -2_i64 as u64;
const DONT_CARE: u64 = -1_i64 as u64;
const NO_UPDATE: u64 = -3_i64 as u64;

#[test]
fn threads_are_created_with_valid_cores_and_priorities() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        for (priority, core, error) in [
            (64, 4, svc::INVALID_CORE_ID),
            (44, DONT_CARE, svc::INVALID_CORE_ID),
            (44, NO_UPDATE, svc::INVALID_CORE_ID),
            (64, 3, svc::INVALID_PRIORITY),
            (64, USE_PROCESS_VALUE, svc::INVALID_PRIORITY),
            (u64::MAX, 0, svc::INVALID_PRIORITY),
            // The process cannot use this one.
            (3, 0, svc::INVALID_PRIORITY),
        ] {
            let result = create_thread([0, 0, 0, 0, priority, core]);
            assert_eq!(result, Err(error), "{priority} {core}");
        }
        let limit = current::process().resource_limit().clone();
        limit.set_limit(Resource::Threads, 1).unwrap();
        let result = create_thread([0, 0, 0, 0, 44, USE_PROCESS_VALUE]);
        assert_eq!(result, Err(svc::LIMIT_REACHED));
    });
}

#[test]
fn threads_start_once() {
    let kernel = Kernel::new();
    let sum = Arc::new(AtomicU64::new(0));
    kernel.run(BITS_64, move || {
        let id = SvcId::StartThread;
        assert_errors(
            id,
            &[
                (&[BAD_HANDLE], svc::INVALID_HANDLE),
                (&[THIS_PROCESS], svc::INVALID_HANDLE),
                (&[THIS_THREAD], svc::INVALID_STATE),
            ],
        );
        let entry = add_function({
            let sum = sum.clone();
            move |registers| {
                let region = ams_kern_base::thread::current().user_region().unwrap();
                sum.store(region.thread_handle.load(Relaxed).into(), Relaxed);
                assert_eq!(registers[..2], [77, 0]);
                supervisor_call(SvcId::ExitThread as u8, [0; 8]);
                panic!("the thread continues");
            }
        });
        let arguments = [0, entry.get(), 77, 0x3000_0000, 43, USE_PROCESS_VALUE];
        let [handle, ..] = create_thread(arguments).unwrap();
        start(handle);
        assert_eq!(sum.load(Relaxed), handle);
        assert_errors(id, &[(&[handle], svc::TERMINATION_REQUESTED)]);
        join(handle);
    });
}

#[test]
fn sleeping_threads_let_others_run() {
    let kernel = Kernel::new();
    let count = Arc::new(AtomicU64::new(0));
    kernel.run(BITS_64, move || {
        let thread = new_thread(44, 0, {
            let count = count.clone();
            move |_| {
                count.fetch_add(1, Relaxed);
            }
        });
        start(thread);
        let sleep = |nanoseconds: i64| {
            supervisor_call(
                SvcId::SleepThread as u8,
                [nanoseconds as u64, 0, 0, 0, 0, 0, 0, 0],
            );
        };
        // This is not a way to yield.
        sleep(-3);
        assert_eq!(count.load(Relaxed), 0);
        sleep(0);
        assert_eq!(count.load(Relaxed), 1);
        join(thread);
        let tick = || ams_kern_arch::timer::tick();
        let before = tick();
        sleep(1_000_000);
        assert!(tick() - before >= 19_200);
    });
}

#[test]
fn priorities_are_checked_and_changed() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let (get, set) = (SvcId::GetThreadPriority, SvcId::SetThreadPriority);
        let other = Other::new();
        assert_errors(
            get,
            &[
                (&[0, BAD_HANDLE], svc::INVALID_HANDLE),
                (&[0, THIS_PROCESS], svc::INVALID_HANDLE),
            ],
        );
        assert_errors(
            set,
            &[
                (&[BAD_HANDLE, 64], svc::INVALID_HANDLE),
                (&[THIS_PROCESS, 64], svc::INVALID_HANDLE),
                (&[other.thread, 64], svc::INVALID_HANDLE),
                (&[THIS_THREAD, 64], svc::INVALID_PRIORITY),
                (&[THIS_THREAD, u64::MAX], svc::INVALID_PRIORITY),
                (&[THIS_THREAD, 3], svc::INVALID_PRIORITY),
            ],
        );
        call(set, &[THIS_THREAD, 40]).unwrap();
        assert_eq!(call(get, &[0, THIS_THREAD]).unwrap()[0], 40);
        assert_eq!(call(get, &[0, other.thread]).unwrap()[0], 44);
        other.end();
    });
}

#[test]
fn core_masks_are_checked_and_changed() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let (get, set) = (SvcId::GetThreadCoreMask, SvcId::SetThreadCoreMask);
        let other = Other::new();
        assert_errors(
            get,
            &[
                (&[0, 0, BAD_HANDLE], svc::INVALID_HANDLE),
                (&[0, 0, THIS_PROCESS], svc::INVALID_HANDLE),
            ],
        );
        assert_errors(
            set,
            &[
                (&[BAD_HANDLE, 9, 0x10], svc::INVALID_HANDLE),
                (&[THIS_PROCESS, 9, 0x10], svc::INVALID_HANDLE),
                (&[other.thread, 9, 0x10], svc::INVALID_HANDLE),
                (&[THIS_THREAD, 9, 0x10], svc::INVALID_CORE_ID),
                (&[THIS_THREAD, 9, 0], svc::INVALID_COMBINATION),
                (&[THIS_THREAD, 1, 0b101], svc::INVALID_COMBINATION),
                (&[THIS_THREAD, 63, 0b101], svc::INVALID_COMBINATION),
                (&[THIS_THREAD, 64, 0b101], svc::INVALID_CORE_ID),
                (&[THIS_THREAD, -4_i64 as u64, 1], svc::INVALID_CORE_ID),
            ],
        );
        let thread = new_thread(45, 0, |_| {});
        let read = || {
            let [core, affinity, ..] = call(get, &[0, 0, thread]).unwrap();
            (core as u32 as i32, affinity)
        };
        assert_eq!(read(), (0, 0b0001));
        for (core, affinity, expected) in [
            (2, 0b110, (2, 0b110)),
            (NO_UPDATE, 0b1100, (2, 0b1100)),
            (DONT_CARE, 0b0011, (-1, 0b0011)),
            // The affinity does not matter here.
            (USE_PROCESS_VALUE, 0xF0, (0, 0b0001)),
        ] {
            call(set, &[thread, core, affinity]).unwrap();
            assert_eq!(read(), expected);
        }
        close(thread);
        slab::destroy_closed();
        other.end();
    });
}

#[test]
fn a_32_bit_process_uses_two_registers_for_an_affinity() {
    let kernel = Kernel::new();
    kernel.run(BITS_32, || {
        let set = |high| call(SvcId::SetThreadCoreMask, &[THIS_THREAD, 0, 0b11, high]);
        assert_eq!(set(1), Err(svc::INVALID_CORE_ID));
        set(0).unwrap();
        let arguments = [0, 0, THIS_THREAD, 9, 9, 9, 6, 7];
        let registers = supervisor_call(SvcId::GetThreadCoreMask as u8, arguments);
        assert_eq!(registers[..4], [0, 0, 0b11, 0]);
    });
}

#[test]
fn threads_have_an_id_and_a_core() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let id = SvcId::GetThreadId;
        let other = Other::new();
        assert_errors(
            id,
            &[
                (&[0, BAD_HANDLE], svc::INVALID_HANDLE),
                (&[0, THIS_PROCESS], svc::INVALID_HANDLE),
            ],
        );
        let own = current::thread().id();
        assert_eq!(call(id, &[0, THIS_THREAD]).unwrap()[0], own);
        assert_ne!(call(id, &[0, other.thread]).unwrap()[0], own);
        let [core, ..] = supervisor_call(SvcId::GetCurrentProcessorNumber as u8, [9; 8]);
        assert_eq!(core, 0);
        other.end();
    });
}

#[test]
fn paused_threads_show_their_registers() {
    const CONTEXT: u64 = 0x6060_0000;
    let kernel = Kernel::new();
    user::simulated::map(CONTEXT, 1);
    kernel.run(BITS_64, || {
        let id = SvcId::GetThreadContext3;
        let other = Other::new();
        let thread = new_thread(43, 0, |_| {
            supervisor_call(
                SvcId::SleepThread as u8,
                [1_000_000, 11, 12, 13, 14, 15, 16, 17],
            );
        });
        start(thread);
        let end = TOO_HIGH - size_of::<ThreadContext>() as u64;
        assert_errors(
            id,
            &[
                (&[TOO_HIGH, BAD_HANDLE], svc::INVALID_HANDLE),
                (&[TOO_HIGH, THIS_PROCESS], svc::INVALID_HANDLE),
                (&[TOO_HIGH, other.thread], svc::INVALID_POINTER),
                (&[end + 8, other.thread], svc::INVALID_POINTER),
                (&[end, other.thread], svc::INVALID_HANDLE),
                (&[UNMAPPED, THIS_THREAD], svc::BUSY),
                (&[UNMAPPED, thread], svc::INVALID_STATE),
            ],
        );
        let object: KRef<Thread> = current::process().get(Handle(thread as u32)).unwrap();
        object.set_activity(ThreadActivity::PAUSED).unwrap();
        assert_errors(id, &[(&[UNMAPPED, thread], svc::INVALID_POINTER)]);
        call(id, &[CONTEXT, thread]).unwrap();
        let bytes = user::simulated::load(CONTEXT, size_of::<ThreadContext>());
        let registers = bytes.as_chunks().0.iter().copied();
        let registers: Vec<u64> = registers.map(u64::from_le_bytes).collect();
        assert_eq!(registers[31], 0x3000_0000);
        object.set_activity(ThreadActivity::RUNNABLE).unwrap();
        drop(object);
        join(thread);
        other.end();
    });
    user::simulated::unmap(CONTEXT, 1);
}
