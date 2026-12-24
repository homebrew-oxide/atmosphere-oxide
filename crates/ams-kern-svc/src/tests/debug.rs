// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use std::sync::atomic::Ordering::Relaxed;

use ams_common::TargetFirmware;
use ams_kern_arch::user;
use ams_kern_base::thread as control;
use ams_results::svc;
use ams_svc::aarch64::ThreadContext;
use ams_svc::{
    DebugEvent, DebugException, DebugInfo, DebugThreadParam, LastThreadInfoFlag, SpecificException,
    SvcId, ilp32, lp64,
};

use super::memory::{PAGE, code_of};
use super::*;

const LIST: u64 = 0x6070_0000;
const FOREVER: u64 = u64::MAX;

const EXCEPTION_HANDLED: u64 = 1;
const ENABLE_EXCEPTION_EVENT: u64 = 2;
const CONTINUE_ALL: u64 = 4;
const CONTINUE_OTHERS: u64 = 8;

/// Runs a process as the debugger of others.
fn run_debugger(main: impl Fn() + Send + Sync + 'static) {
    let kernel = Kernel::new();
    user::simulated::map(LIST, 1);
    kernel.run(BITS_64, move || {
        main();
        slab::destroy_closed();
    });
    user::simulated::unmap(LIST, 1);
}

/// Attaches to a process, without the checks of the call.
fn attach(process: &KRef<Process>) -> u64 {
    add(KernelObject::Debug(Debug::attach(process).unwrap()))
}

fn load<const N: usize>(address: u64) -> [u64; N] {
    let mut words = [0; N];
    let bytes = user::simulated::load(address, N * 8);
    for (word, bytes) in words.iter_mut().zip(bytes.as_chunks().0) {
        *word = u64::from_le_bytes(*bytes);
    }
    words
}

fn next_event(debug: u64) -> Result<lp64::DebugEventInfo> {
    call(SvcId::GetDebugEvent, &[LIST, debug])?;
    let bytes = user::simulated::load(LIST, size_of::<lp64::DebugEventInfo>());
    Ok(bytemuck::pod_read_unaligned(&bytes))
}

fn wait_for_event(debug: u64) -> lp64::DebugEventInfo {
    let object: KRef<Debug> = current::process().get(Handle(debug as u32)).unwrap();
    sync::wait(&[object.key()], Timeout::Forever).unwrap();
    next_event(debug).unwrap()
}

fn skip_events(debug: u64) {
    while next_event(debug).is_ok() {}
}

fn resume(debug: u64) {
    let arguments = [debug, CONTINUE_ALL | ENABLE_EXCEPTION_EVENT, 0, 0];
    call(SvcId::ContinueDebugEvent, &arguments).unwrap();
}

#[test]
fn debuggers_need_debug_mode() {
    run_debugger(|| {
        kernel::set_settings(Settings::empty());
        for id in [
            SvcId::DebugActiveProcess,
            SvcId::BreakDebugProcess,
            SvcId::TerminateDebugProcess,
            SvcId::GetDebugEvent,
            SvcId::ContinueDebugEvent,
            SvcId::GetThreadList,
            SvcId::GetDebugThreadContext,
            SvcId::SetDebugThreadContext,
            SvcId::SetHardwareBreakPoint,
            SvcId::GetDebugThreadParam,
            SvcId::ReadDebugProcessMemory,
            SvcId::WriteDebugProcessMemory,
        ] {
            // Whatever is wrong with the arguments.
            assert_errors(id, &[(&[u64::MAX; 6], svc::NOT_IMPLEMENTED)]);
        }
        let id = SvcId::GetDebugFutureThreadInfo;
        assert_errors(id, &[(&[0, 0, BAD_HANDLE, 0], svc::NO_THREAD)]);
        assert_errors(SvcId::GetLastThreadInfo, &[(&[], svc::NO_THREAD)]);
    });
}

#[test]
fn processes_must_allow_a_debugger() {
    run_debugger(|| {
        let id = SvcId::DebugActiveProcess;
        let other = Other::new();
        let own = current::process().id();
        assert_errors(
            id,
            &[
                (&[0, 0], svc::INVALID_PROCESS_ID),
                (&[0, other.thread], svc::INVALID_PROCESS_ID),
                (&[0, own], svc::INVALID_STATE),
                // Neither of them has the right.
                (&[0, other.process.id()], svc::INVALID_STATE),
            ],
        );
        other.end();
    });
}

#[test]
fn calls_of_debuggers_check_their_handle_in_order() {
    run_debugger(|| {
        let end = TOO_HIGH - 8;
        for handle in [BAD_HANDLE, 0, THIS_PROCESS, THIS_THREAD] {
            for id in [SvcId::BreakDebugProcess, SvcId::TerminateDebugProcess] {
                assert_errors(id, &[(&[handle], svc::INVALID_HANDLE)]);
            }
            assert_errors(
                SvcId::GetDebugEvent,
                &[
                    (&[TOO_HIGH, handle], svc::INVALID_POINTER),
                    (&[end, handle], svc::INVALID_POINTER),
                    (&[UNMAPPED, handle], svc::INVALID_HANDLE),
                ],
            );
            assert_errors(
                SvcId::ContinueDebugEvent,
                &[
                    (&[handle, 0x10, end, 0x61], svc::INVALID_ENUM_VALUE),
                    (&[handle, 0xC, end, 0x61], svc::INVALID_ENUM_VALUE),
                    (&[handle, 0, end, 0x61], svc::OUT_OF_RANGE),
                    (&[handle, 0, end, u64::MAX], svc::OUT_OF_RANGE),
                    (&[handle, 0, end, 2], svc::INVALID_POINTER),
                    (&[handle, 0, UNMAPPED, 0x60], svc::INVALID_POINTER),
                    (&[handle, 0, LIST, 0x60], svc::INVALID_HANDLE),
                    (&[handle, 0, end, 0], svc::INVALID_HANDLE),
                ],
            );
            assert_errors(
                SvcId::GetDebugThreadContext,
                &[
                    (&[end, handle, 0, 0x10], svc::INVALID_POINTER),
                    (&[UNMAPPED, handle, 0, 0x10], svc::INVALID_ENUM_VALUE),
                    (&[UNMAPPED, handle, 0, 1 << 30], svc::INVALID_ENUM_VALUE),
                    (&[UNMAPPED, handle, 0, 0xF], svc::INVALID_HANDLE),
                ],
            );
            assert_errors(
                SvcId::SetDebugThreadContext,
                &[
                    (&[handle, 0, end, 0x10], svc::INVALID_POINTER),
                    (&[handle, 0, UNMAPPED, 0x10], svc::INVALID_ENUM_VALUE),
                    (&[handle, 0, UNMAPPED, 3 << 30], svc::INVALID_ENUM_VALUE),
                    (&[handle, 0, UNMAPPED, 1 << 30], svc::INVALID_POINTER),
                    (&[handle, 0, LIST, 1 << 31], svc::INVALID_HANDLE),
                ],
            );
            assert_errors(
                SvcId::GetDebugThreadParam,
                &[(&[0, 0, handle, 0, 9], svc::INVALID_HANDLE)],
            );
            assert_errors(
                SvcId::GetDebugFutureThreadInfo,
                &[(&[0, 0, handle, 0], svc::INVALID_HANDLE)],
            );
        }
    });
}

#[test]
fn debuggers_read_events_and_continue() {
    run_debugger(|| {
        let other = Other::new();
        let debug = attach(&other.process);
        let created = next_event(debug).unwrap();
        assert_eq!(
            (created.kind, created.flags),
            (DebugEvent::CREATE_PROCESS, 1)
        );
        let id = other.process.id();
        let Some(DebugInfo::CreateProcess { process_id, .. }) = created.info() else {
            panic!("wrong {created:?}");
        };
        assert_eq!((process_id, created.thread_id), (id, 0));
        // An event is lost if the process has no memory for it.
        let lost = call(SvcId::GetDebugEvent, &[UNMAPPED, debug]);
        assert_eq!(lost, Err(svc::INVALID_POINTER));
        let attached = next_event(debug).unwrap();
        assert_eq!(attached.kind, DebugEvent::EXCEPTION);
        assert_eq!(next_event(debug), Err(svc::NO_EVENT));

        resume(debug);
        let stop = SvcId::BreakDebugProcess;
        call(stop, &[debug]).unwrap();
        let arguments = [debug, CONTINUE_ALL, 0, 0];
        assert_errors(SvcId::ContinueDebugEvent, &[(&arguments, svc::BUSY)]);
        let stopped = next_event(debug).unwrap();
        assert!(matches!(
            stopped.info(),
            Some(DebugInfo::Exception {
                specific: SpecificException::DebuggerBreak { .. },
                ..
            })
        ));

        // Only the named thread continues.
        let [thread] = [call(SvcId::GetThreadId, &[0, other.thread]).unwrap()[0]];
        let suspended = || {
            let state = DebugThreadParam::STATE.0.into();
            call(SvcId::GetDebugThreadParam, &[0, 0, debug, thread, state]).unwrap()[1]
        };
        user::simulated::store(LIST, &thread.to_le_bytes());
        let resume_named = |flags| {
            call(SvcId::ContinueDebugEvent, &[debug, flags, LIST, 1]).unwrap();
        };
        assert_eq!(suspended(), 1);
        resume_named(CONTINUE_OTHERS);
        assert_eq!(suspended(), 1);
        resume_named(EXCEPTION_HANDLED);
        assert_eq!(suspended(), 0);

        call(SvcId::TerminateDebugProcess, &[debug]).unwrap();
        assert_eq!(other.process.exit_tag(), -1);
        for id in [stop, SvcId::ContinueDebugEvent] {
            assert_errors(id, &[(&[debug, 0, 0, 0], svc::PROCESS_TERMINATED)]);
        }
        call(SvcId::TerminateDebugProcess, &[debug]).unwrap();
        close(debug);
        other.end();
    });
}

#[test]
fn a_32_bit_debugger_gets_short_events() {
    let kernel = Kernel::new();
    user::simulated::map(LIST, 1);
    kernel.run(BITS_32, || {
        let other = Other::new();
        let debug = attach(&other.process);
        call(SvcId::GetDebugEvent, &[LIST, debug]).unwrap();
        let bytes = user::simulated::load(LIST, size_of::<ilp32::DebugEventInfo>());
        let event: ilp32::DebugEventInfo = bytemuck::pod_read_unaligned(&bytes);
        assert!(matches!(
            event.info(),
            Some(DebugInfo::CreateProcess { name, .. }) if name == *b"simulation\0\0"
        ));
        close(debug);
        other.end();
        slab::destroy_closed();
    });
    user::simulated::unmap(LIST, 1);
}

#[test]
fn debuggers_read_and_change_registers() {
    const GENERAL: u64 = 1;
    run_debugger(|| {
        let (get, set) = (SvcId::GetDebugThreadContext, SvcId::SetDebugThreadContext);
        // It is not in a call that forbids changes.
        let process = new_process(BITS_64, &[], |_| {});
        let debug = attach(&process);
        skip_events(debug);
        resume(debug);
        run_process(&process);
        let id = wait_for_event(debug).thread_id;
        let own = current::thread().id();
        assert_errors(
            get,
            &[
                (&[LIST, debug, 0, 0], svc::INVALID_ID),
                (&[LIST, debug, own, 0], svc::INVALID_ID),
                (&[UNMAPPED, debug, id, 0], svc::INVALID_POINTER),
            ],
        );
        assert_errors(set, &[(&[debug, own, LIST, 0], svc::INVALID_ID)]);
        let context = ThreadContext {
            r: std::array::from_fn(|index| index as u64 + 1),
            ..Default::default()
        };
        user::simulated::store(LIST, bytemuck::bytes_of(&context));
        call(set, &[debug, id, LIST, GENERAL]).unwrap();
        user::simulated::store(LIST, &[0; 0x300]);
        call(get, &[LIST, debug, id, GENERAL]).unwrap();
        assert_eq!(load::<4>(LIST), [1, 2, 3, 4]);

        resume(debug);
        let running = call(get, &[LIST, debug, id, GENERAL]);
        assert!(running.is_err());
        call(SvcId::TerminateDebugProcess, &[debug]).unwrap();
        close(debug);
    });
}

#[test]
fn debuggers_ask_about_threads() {
    run_debugger(|| {
        let id = SvcId::GetDebugThreadParam;
        let other = Other::new();
        let debug = attach(&other.process);
        let [thread, ..] = call(SvcId::GetThreadId, &[0, other.thread]).unwrap();
        let own = current::thread().id();
        assert_errors(
            id,
            &[
                (&[0, 0, debug, 0, 9], svc::INVALID_THREAD_ID),
                (&[0, 0, debug, own, 9], svc::INVALID_THREAD_ID),
                (&[0, 0, debug, thread, 9], svc::INVALID_ENUM_VALUE),
            ],
        );
        let get = |which: DebugThreadParam| {
            let [out_64, out_32, ..] = call(id, &[0, 0, debug, thread, which.0.into()]).unwrap();
            (out_64, out_32)
        };
        assert_eq!(get(DebugThreadParam::PRIORITY), (0, 44));
        // It waits, and the debugger has stopped it.
        assert_eq!(get(DebugThreadParam::STATE), (0, 1));
        assert_eq!(get(DebugThreadParam::IDEAL_CORE), (0, 0));
        assert_eq!(get(DebugThreadParam::CURRENT_CORE), (0, 0));
        assert_eq!(get(DebugThreadParam::AFFINITY_MASK), (0, 1));
        assert_eq!(get(DebugThreadParam::UNKNOWN5), (0, 1));
        close(debug);
        other.end();
    });
}

#[test]
fn threads_are_listed() {
    run_debugger(|| {
        let id = SvcId::GetThreadList;
        let other = Other::new();
        let own = current::thread().id();
        let [thread, ..] = call(SvcId::GetThreadId, &[0, other.thread]).unwrap();
        assert_errors(
            id,
            &[
                (&[0, TOO_HIGH, u64::MAX, BAD_HANDLE], svc::OUT_OF_RANGE),
                (&[0, TOO_HIGH, 1, BAD_HANDLE], svc::INVALID_POINTER),
                (&[0, TOO_HIGH, 0, BAD_HANDLE], svc::INVALID_HANDLE),
                (&[0, TOO_HIGH, 0, THIS_PROCESS], svc::INVALID_HANDLE),
                (&[0, TOO_HIGH, 0, THIS_THREAD], svc::INVALID_HANDLE),
                (&[0, UNMAPPED, 1, other.handle], svc::INVALID_POINTER),
            ],
        );
        let debug = attach(&other.process);
        for handle in [other.handle, debug] {
            user::simulated::store(LIST, &[0; 16]);
            assert_eq!(call(id, &[0, LIST, 0, handle]).unwrap()[0], 1);
            assert_eq!(load(LIST), [0; 2]);
            assert_eq!(call(id, &[0, LIST, 2, handle]).unwrap()[0], 1);
            assert_eq!(load(LIST), [thread, 0]);
        }
        let [count, ..] = call(id, &[0, LIST, 8, 0]).unwrap();
        let ids: [u64; 8] = load(LIST);
        let ids = &ids[..count as usize];
        assert!(ids.is_sorted());
        assert!(ids.contains(&own) && ids.contains(&thread));
        close(debug);
        other.end();
    });
}

#[test]
fn processes_stop_for_their_debugger() {
    const NOTIFICATION: u64 = 0x8000_0000;
    run_debugger(|| {
        let process = new_process(BITS_64, &all_calls(), |_| {
            supervisor_call(SvcId::Break as u8, [NOTIFICATION | 4, 5, 6, 0, 0, 0, 0, 0]);
            supervisor_call(SvcId::Break as u8, [2, 0x10, 0x20, 0, 0, 0, 0, 0]);
            supervisor_call(SvcId::ExitProcess as u8, [0; 8]);
        });
        let debug = attach(&process);
        skip_events(debug);
        resume(debug);
        run_process(&process);
        let mut breaks = std::vec![];
        while process.state() != ProcessState::TERMINATED {
            if let Some(DebugInfo::Exception { specific, .. }) = wait_for_event(debug).info() {
                assert_eq!(specific.kind(), DebugException::USER_BREAK);
                breaks.push(specific);
            }
            let arguments = [debug, CONTINUE_ALL | ENABLE_EXCEPTION_EVENT, 0, 0];
            let _ = call(SvcId::ContinueDebugEvent, &arguments);
        }
        assert_eq!(breaks.len(), 2);
        close(debug);

        // Without a debugger only the second one ends the process.
        let process = new_process(BITS_64, &all_calls(), |_| {
            supervisor_call(SvcId::Break as u8, [NOTIFICATION, 0, 0, 0, 0, 0, 0, 0]);
            supervisor_call(SvcId::Break as u8, [0; 8]);
            panic!("the process continues");
        });
        run_process(&process);
        wait_for_end(&process);
        assert_eq!(process.exit_tag(), -1);
    });
}

#[test]
fn debuggers_copy_memory() {
    run_debugger(|| {
        let (read_memory, write_memory) = (
            SvcId::ReadDebugProcessMemory,
            SvcId::WriteDebugProcessMemory,
        );
        let other = Other::new();
        let code = code_of(&other.process);
        let debug = attach(&other.process);
        let size = u64::MAX - 7;
        // Debuggers see no memory that the process cannot read.
        let hidden = call(read_memory, &[LIST, debug, code, 8]);
        assert_eq!(hidden, Err(svc::INVALID_CURRENT_MEMORY));
        let set_code = SvcId::SetProcessMemoryPermission;
        call(set_code, &[other.handle, code, PAGE, 5]).unwrap();
        assert_errors(
            read_memory,
            &[
                (&[LIST, BAD_HANDLE, code, 0], svc::INVALID_SIZE),
                (&[LIST, BAD_HANDLE, 8, size], svc::INVALID_CURRENT_MEMORY),
                (&[8, BAD_HANDLE, 0, size], svc::INVALID_CURRENT_MEMORY),
                (&[LIST, BAD_HANDLE, code, 8], svc::INVALID_HANDLE),
                (&[LIST, other.handle, code, 8], svc::INVALID_HANDLE),
                (&[LIST, debug, UNMAPPED, 8], svc::INVALID_CURRENT_MEMORY),
                (&[LIST, debug, TOO_HIGH, 8], svc::INVALID_CURRENT_MEMORY),
                (&[UNMAPPED, debug, code, 8], svc::INVALID_POINTER),
            ],
        );
        assert_errors(
            write_memory,
            &[
                (&[BAD_HANDLE, LIST, code, 0], svc::INVALID_SIZE),
                (&[BAD_HANDLE, LIST, 8, size], svc::INVALID_CURRENT_MEMORY),
                (&[BAD_HANDLE, 8, 0, size], svc::INVALID_CURRENT_MEMORY),
                (&[BAD_HANDLE, LIST, code, 8], svc::INVALID_HANDLE),
                (&[debug, LIST, UNMAPPED, 8], svc::INVALID_CURRENT_MEMORY),
                (&[debug, UNMAPPED, code, 8], svc::INVALID_CURRENT_MEMORY),
            ],
        );
        user::simulated::store(LIST, &0x1122_3344_u64.to_le_bytes());
        // A process cannot write its code itself.
        call(write_memory, &[debug, LIST, code + 0x10, 8]).unwrap();
        user::simulated::store(LIST, &[0; 8]);
        call(read_memory, &[LIST, debug, code + 0x10, 8]).unwrap();
        assert_eq!(load(LIST), [0x1122_3344]);
        close(debug);
        slab::destroy_closed();
        other.end();
    });
}

#[test]
fn debuggers_set_break_points() {
    run_debugger(|| {
        const LINKED: u64 = 1 << 20;
        let id = SvcId::SetHardwareBreakPoint;
        assert_errors(
            id,
            &[
                (&[32, 0, 0], svc::INVALID_ENUM_VALUE),
                (&[0, 1, 0], svc::INVALID_COMBINATION),
            ],
        );
        call(id, &[1, LINKED | 0xF << 5 | 1, 0x4000]).unwrap();
        let point = ams_kern_arch::debug::registers().break_points[1];
        assert_eq!(point.1, 0x4000);
        call(id, &[1, 0, 0]).unwrap();
    });
}

#[test]
fn threads_wait_together_for_a_time() {
    run_debugger(|| {
        let id = SvcId::GetDebugFutureThreadInfo;
        let other = Other::new();
        let debug = attach(&other.process);
        // The other process was the last one on this core.
        let [thread, ..] = call(SvcId::GetThreadId, &[0, other.thread]).unwrap();
        let [_, _, _, _, last, ..] = call(id, &[0, 0, debug, 0]).unwrap();
        assert_eq!(last, thread);

        let waiter = new_thread(43, debug, move |debug| {
            let result = call(id, &[0, 0, debug, FOREVER]);
            assert!(matches!(result, Err(svc::NO_THREAD | svc::UNKNOWN_THREAD)));
            let region = control::current().user_region().unwrap();
            region.interrupt_flag.store(5, Relaxed);
        });
        start(waiter);
        let start = ams_kern_arch::timer::tick();
        assert!(call(id, &[0, 0, debug, 1_000_000]).is_err());
        assert!(ams_kern_arch::timer::tick() - start >= 19_200);
        // The end of this wait was the one of the other, too.
        join(waiter);
        close(debug);
        other.end();
    });
}

#[test]
fn a_process_sees_its_last_thread() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let id = SvcId::GetLastThreadInfo;
        let other = Other::new();
        assert_errors(id, &[(&[], svc::UNKNOWN_THREAD)]);
        other.end();

        let sleeper = new_thread(44, 0, |_| {
            supervisor_call(SvcId::SleepThread as u8, [1_000_000, 0, 0, 0, 0, 0, 0, 0]);
        });
        let object: KRef<Thread> = current::process().get(Handle(sleeper as u32)).unwrap();
        let region = object.control().user_region_address().get();
        drop(object);
        start(sleeper);
        supervisor_call(SvcId::SleepThread as u8, [0; 8]);
        let expected = [
            region,
            u64::from(LastThreadInfoFlag::THREAD_IN_SYSTEM_CALL.bits()),
        ];
        let last = call(id, &[]).unwrap();
        assert_eq!(last[4..6], expected);
        assert_eq!(last[1], 0x3000_0000);

        // Old firmware has a call that waits first, where another one is now.
        let firmware = kernel::target_firmware();
        kernel::set_target_firmware(TargetFirmware::V5_1_0);
        let legacy = call(SvcId::GetDebugFutureThreadInfo, &[]).unwrap();
        assert_eq!(legacy[..6], last[..6]);
        kernel::set_target_firmware(firmware);
        join(sleeper);
    });
}

#[test]
fn the_oldest_firmware_continues_one_thread() {
    run_debugger(|| {
        let id = SvcId::ContinueDebugEvent;
        let other = Other::new();
        let debug = attach(&other.process);
        while next_event(debug).is_ok() {}
        let firmware = kernel::target_firmware();
        kernel::set_target_firmware(TargetFirmware::V2_3_0);
        assert_errors(
            id,
            &[
                (&[BAD_HANDLE, 0x10, 0], svc::INVALID_ENUM_VALUE),
                (&[BAD_HANDLE, 0, 0], svc::INVALID_HANDLE),
            ],
        );
        assert_eq!(other.process.state(), ProcessState::DEBUG_BREAK);
        call(id, &[debug, CONTINUE_ALL, 0]).unwrap();
        assert_eq!(other.process.state(), ProcessState::RUNNING_ATTACHED);
        kernel::set_target_firmware(firmware);
        close(debug);
        other.end();
    });
}
