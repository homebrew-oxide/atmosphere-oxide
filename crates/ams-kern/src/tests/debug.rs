// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use std::iter;

use ams_kern_arch::debug as registers;
use ams_kern_arch::exception::ExceptionContext;
use ams_kern_core::scheduler::Suspension;
use ams_svc::{
    BreakPointType, BreakReason, ContinueFlag, DebugEventFlag, DebugException, DebugInfo,
    HardwareBreakPointRegisterName, ProcessExitReason, SpecificException, ThreadContextFlag,
    ThreadExitReason, YieldType,
};

use super::*;
use crate::debug::{self, Debug, Event};

const CONTINUE: ContinueFlag =
    ContinueFlag::CONTINUE_ALL.union(ContinueFlag::ENABLE_EXCEPTION_EVENT);
const HANDLED: ContinueFlag = CONTINUE.union(ContinueFlag::EXCEPTION_HANDLED);

/// Runs a debugger as a process of its own.
fn run_debugger(kernel: &Kernel, run: impl Fn() + Send + Sync + 'static) {
    kernel.run(move || {
        kernel::set_settings(Settings::empty());
        let debugger = new_process(BITS_64, &CALLS, move |_| {
            run();
            slab::destroy_closed();
            Process::exit_current(1);
        });
        assert_eq!(run_to_end(&debugger), 1);
    });
}

fn wait_for_event(debug: &Debug) -> Event {
    sync::wait(&[debug.key()], Timeout::Forever).unwrap();
    debug.next_event().unwrap()
}

/// Takes the events that every debugger gets first, and returns the identifiers of
/// the threads.
fn take_first_events(debug: &Debug) -> Vec<u64> {
    let first = debug.next_event().unwrap();
    assert!(matches!(first.info, DebugInfo::CreateProcess { .. }));
    let mut threads = vec![];
    loop {
        let event = debug.next_event().unwrap();
        match event.info {
            DebugInfo::CreateThread { thread_id, .. } => threads.push(thread_id),
            DebugInfo::Exception { specific, .. } => {
                assert_eq!(specific.kind(), DebugException::DEBUGGER_ATTACHED);
                assert_eq!(event.thread_id, 0);
                return threads;
            }
            info => panic!("unexpected {info:?}"),
        }
    }
}

#[test]
fn debuggers_follow_a_process_from_its_start() {
    let kernel = Kernel::new();
    let log = Log::default();
    let written = log.clone();
    run_debugger(&kernel, move || {
        let log = written.clone();
        let process = new_process(BITS_64, &CALLS, move |_| {
            log.add("started");
            let next = raise(undefined_instruction(), |registers| {
                registers.pc = 0x5000;
                registers.x[3] = 33;
            });
            log.add(format!("continued at {:#x} with {}", next.pc, next.x[3]));
        });
        let debug = Debug::attach(&process).unwrap();
        assert_eq!(process.state(), ProcessState::CREATED_ATTACHED);
        assert!(Debug::attach(&process).is_err_and(|error| error == svc::BUSY));
        assert!(take_first_events(&debug).is_empty());
        assert_eq!(debug.next_event(), Err(svc::NO_EVENT));
        assert_eq!(debug.continue_process(CONTINUE, &[]), Ok(()));
        let ready = sync::wait(&[debug.key()], Timeout::Poll);
        assert_eq!(ready, Err(svc::TIMED_OUT.into()));

        // The first thread stops before it is in the process.
        run_process(&process);
        assert_eq!(process.state(), ProcessState::RUNNING_ATTACHED);
        let event = wait_for_event(&debug);
        let id = event.thread_id;
        let thread = Thread::from_id(id).unwrap();
        let tls_address = thread.control().user_region_address().get();
        let creation = DebugInfo::CreateThread {
            thread_id: id,
            tls_address,
        };
        assert_eq!(event, Event::new(id, creation));
        assert_eq!(process.state(), ProcessState::DEBUG_BREAK);
        let mut context = Default::default();
        debug
            .thread_context(id, ThreadContextFlag::CONTROL, &mut context)
            .unwrap();
        assert_eq!(context.pc, process.program().code_address.get());
        assert!(written.take().is_empty());

        assert_eq!(debug.continue_process(CONTINUE, &[]), Ok(()));
        assert_eq!(process.state(), ProcessState::RUNNING_ATTACHED);
        let running = debug.thread_context(id, ThreadContextFlag::ALL, &mut context);
        assert_eq!(running, Err(svc::INVALID_STATE));
        let info = DebugInfo::Exception {
            address: 0x5000,
            specific: SpecificException::UndefinedInstruction { instruction: 0 },
        };
        assert_eq!(wait_for_event(&debug), Event::new(id, info));
        assert_eq!(written.take(), ["started"]);
        let parts = ThreadContextFlag::GENERAL | ThreadContextFlag::CONTROL;
        debug.thread_context(id, parts, &mut context).unwrap();
        assert_eq!((context.pc, context.r[3]), (0x5000, 33));
        context.pc += 4;
        context.r[3] = 34;
        assert_eq!(debug.set_thread_context(id, &context, parts), Ok(()));
        let unknown = debug.thread_context(1, parts, &mut context);
        assert_eq!(unknown, Err(svc::INVALID_ID));

        assert_eq!(debug.continue_process(HANDLED, &[]), Ok(()));
        let exit = wait_for_event(&debug);
        assert_eq!(written.take(), ["continued at 0x5004 with 34"]);
        let reason = ThreadExitReason::EXIT_THREAD;
        assert_eq!(exit, Event::new(id, DebugInfo::ExitThread { reason }));
        drop(thread);
        assert_eq!(debug.continue_process(CONTINUE, &[]), Ok(()));
        let exit = wait_for_event(&debug);
        assert_eq!((exit.flags, exit.thread_id), (DebugEventFlag::empty(), 0));
        let reason = ProcessExitReason::TERMINATE_PROCESS;
        assert_eq!(exit.info, DebugInfo::ExitProcess { reason });
        wait_for_state(&process, ProcessState::TERMINATED);
        // Nothing happens anymore, but nobody has to wait for that.
        assert_eq!(sync::wait(&[debug.key()], Timeout::Poll), Ok(0));
        assert_eq!(debug.stop_process(), Err(svc::PROCESS_TERMINATED));
        let continued = debug.continue_process(CONTINUE, &[]);
        assert_eq!(continued, Err(svc::PROCESS_TERMINATED));
    });
}

#[test]
fn debuggers_stop_running_processes() {
    let kernel = Kernel::new();
    run_debugger(&kernel, || {
        let process = new_process(BITS_64, &CALLS, |_| {
            let entry = add_function(|_| wait_forever([0; 8]));
            Thread::run(&new_thread(30, entry, 0).unwrap()).unwrap();
            wait_forever([0; 8]);
        });
        run_process(&process);
        // Both of its threads run until they wait.
        sched::lock().yield_current_thread(YieldType::WITHOUT_CORE_MIGRATION);
        {
            let debug = Debug::attach(&process).unwrap();
            let threads = take_first_events(&debug);
            let [main, other] = threads[..] else {
                panic!("wrong threads: {threads:?}");
            };
            assert_eq!(process.state(), ProcessState::DEBUG_BREAK);
            let is_suspended = |id| {
                let thread = Thread::from_id(id).unwrap();
                sched::lock().is_suspend_requested(thread.key(), Suspension::DEBUG)
            };
            assert_eq!([main, other].map(is_suspended), [true, true]);

            let named = ContinueFlag::empty();
            assert_eq!(debug.continue_process(named, &[other, 1]), Ok(()));
            assert_eq!([main, other].map(is_suspended), [true, false]);
            assert_eq!(process.state(), ProcessState::DEBUG_BREAK);
            let others = ContinueFlag::CONTINUE_OTHERS;
            assert_eq!(debug.continue_process(others, &[other]), Ok(()));
            assert_eq!([main, other].map(is_suspended), [false, false]);
            assert_eq!(process.state(), ProcessState::RUNNING_ATTACHED);

            assert_eq!(debug.stop_process(), Ok(()));
            let busy = debug.continue_process(CONTINUE, &[]);
            assert_eq!(busy, Err(svc::BUSY));
            let event = debug.next_event().unwrap();
            let DebugInfo::Exception {
                specific: SpecificException::DebuggerBreak { active_thread_ids },
                ..
            } = event.info
            else {
                panic!("unexpected {event:?}");
            };
            // The other cores never had something to do.
            let unknown = -2_i64 as u64;
            assert_eq!(active_thread_ids[1..], [unknown; 3]);
            assert!(threads.contains(&active_thread_ids[0]));
            let (_, interrupted) = debug.interrupted_thread().unwrap();
            assert_eq!(interrupted, active_thread_ids[0]);
            assert_eq!([main, other].map(is_suspended), [true, true]);
            let step = ThreadContextFlag::SET_SINGLE_STEP;
            assert_eq!(
                debug.set_thread_context(main, &Default::default(), step),
                Ok(())
            );
        }
        // The end of the debugger lets the process continue.
        slab::destroy_closed();
        assert!(!process.is_attached_to_debugger());
        assert_eq!(process.state(), ProcessState::RUNNING);
        process.terminate(3).unwrap();
        assert_eq!(process.exit_tag(), 3);

        let new = new_process(BITS_64, &CALLS, |_| {});
        let key = sched::lock().create_object().unwrap();
        let result = new.attach_debugger(key, true);
        assert_eq!(result, Err(svc::INVALID_STATE));
        sched::lock().remove_object(key);
    });
}

#[test]
fn debuggers_continue_a_crashed_process() {
    let kernel = Kernel::new();
    run_debugger(&kernel, || {
        let flags = BITS_64 | CreateProcessParameterFlag::ENABLE_JIT_DEBUG;
        let process = new_process(flags, &CALLS, |_| {
            raise(undefined_instruction(), |registers| registers.pc = 0x5000);
            supervisor_call(SvcId::ExitProcess as u8, [5, 0, 0, 0, 0, 0, 0, 0]);
        });
        run_process(&process);
        wait_for_state(&process, ProcessState::CRASHED);
        {
            let debug = Debug::attach(&process).unwrap();
            assert!(matches!(
                debug.next_event().unwrap().info,
                DebugInfo::CreateProcess { .. }
            ));
            let id = debug.next_event().unwrap().thread_id;
            let reason = debug.next_event().unwrap();
            assert_eq!(reason.thread_id, id);
            assert!(matches!(
                reason.info,
                DebugInfo::Exception {
                    address: 0x5000,
                    specific: SpecificException::UndefinedInstruction { .. }
                }
            ));
        }
        // Without a debugger it stays where it was.
        slab::destroy_closed();
        assert_eq!(process.state(), ProcessState::CRASHED);
        let debug = Debug::attach(&process).unwrap();
        while debug.next_event().is_ok() {}
        assert_eq!(debug.continue_process(CONTINUE, &[]), Ok(()));
        let reason = ProcessExitReason::EXIT_PROCESS;
        let exit = DebugInfo::ExitProcess { reason };
        while wait_for_event(&debug).info != exit {
            debug.continue_process(CONTINUE, &[]).unwrap();
        }
        wait_for_state(&process, ProcessState::TERMINATED);
        assert_eq!(process.exit_tag(), 5);
    });
}

#[test]
fn the_next_debugger_finds_a_process_where_the_last_one_left_it() {
    let kernel = Kernel::new();
    run_debugger(&kernel, || {
        let flags = BITS_64 | CreateProcessParameterFlag::ENABLE_JIT_DEBUG;
        let process = new_process(flags, &CALLS, |_| {
            let reason = u64::from(BreakReason::PANIC.0);
            supervisor_call(SvcId::Break as u8, [reason, 0x10, 0x20, 0, 0, 0, 0, 0]);
        });
        {
            let debug = Debug::attach(&process).unwrap();
            take_first_events(&debug);
            debug.continue_process(CONTINUE, &[]).unwrap();
            run_process(&process);
            let id = wait_for_event(&debug).thread_id;
            debug.continue_process(CONTINUE, &[]).unwrap();
            assert_eq!(wait_for_event(&debug).thread_id, id);
            let part = ThreadContextFlag::CONTROL;
            let mut context = Default::default();
            debug.thread_context(id, part, &mut context).unwrap();
            context.pc = 0x7000;
            debug.set_thread_context(id, &context, part).unwrap();
        }
        slab::destroy_closed();
        wait_for_state(&process, ProcessState::CRASHED);
        let debug = Debug::attach(&process).unwrap();
        let mut events = iter::from_fn(|| debug.next_event().ok());
        let info = DebugInfo::Exception {
            address: 0x7000,
            specific: SpecificException::UserBreak {
                reason: BreakReason::PANIC,
                address: 0x10,
                size: 0x20,
            },
        };
        assert!(events.any(|event| event.info == info));
        debug.terminate_process();
    });
}

#[test]
fn processes_stop_themselves() {
    let kernel = Kernel::new();
    let log = Log::default();
    let written = log.clone();
    run_debugger(&kernel, move || {
        let log = written.clone();
        let main = move |_: Registers| {
            let notification = BreakReason::POST_LOAD_DLL.0;
            let flag = BreakReason::NOTIFICATION_ONLY_FLAG.0;
            debug::user_break(BreakReason(notification | flag), 0x10, 0x20);
            log.add("told");
            debug::user_break(BreakReason::PANIC, 0x30, 0x40);
            log.add("survived");
            let call = Cause::Synchronous(ExceptionRegisters {
                esr: 0x15 << 26 | SvcId::Break as u64,
                ..Default::default()
            });
            let next = raise(call, |registers| {
                registers.pc = 0x7004;
                registers.psr |= ExceptionContext::PSR_STEP;
                registers.x[..3].copy_from_slice(&[0, 0x50, 0x60]);
            });
            // The next step ends before the repeated instruction.
            assert_eq!(next.psr & ExceptionContext::PSR_STEP, 0);
            log.add(format!("repeats {:#x} with {:#x}", next.pc, next.x[1]));
        };
        let process = new_process(BITS_64, &CALLS, main.clone());
        assert_eq!(run_to_end(&process), -1);
        assert_eq!(written.take(), ["told"]);

        let process = new_process(BITS_64, &CALLS, main);
        let debug = Debug::attach(&process).unwrap();
        take_first_events(&debug);
        debug.continue_process(CONTINUE, &[]).unwrap();
        run_process(&process);
        let mut reasons = vec![];
        while process.state() != ProcessState::TERMINATED {
            if let DebugInfo::Exception {
                specific: SpecificException::UserBreak { address, .. },
                ..
            } = wait_for_event(&debug).info
            {
                reasons.push(address);
            }
            let _ = debug.continue_process(CONTINUE, &[]);
        }
        assert_eq!(reasons, [0x10, 0x30, 0x50]);
        // The call has no results, so it clears its parameters.
        assert_eq!(
            written.take(),
            ["told", "survived", "repeats 0x7000 with 0x0"]
        );
    });
}

#[test]
fn break_points_only_stop_processes() {
    type Name = HardwareBreakPointRegisterName;
    let kernel = Kernel::new();
    run_debugger(&kernel, || {
        const LINKED: u64 = 1 << 20;
        const PROCESS: u64 = 1 << 21;
        const RIGHTS: u64 = 1 << 14 | 2 << 1;
        let set = debug::set_hardware_break_point;

        assert_eq!(set(Name::I0, LINKED | 0xF << 5 | 1, 0x1000), Ok(()));
        let control = registers::registers().break_points[0];
        assert_eq!(control, (LINKED | 0xF << 5 | 1 | RIGHTS, 0x1000));
        assert_eq!(set(Name::I0, LINKED | 0xF << 5, 0x1000), Ok(()));
        assert_eq!(registers::registers().break_points[0], (0, 0));
        for (flags, error) in [
            (1, svc::INVALID_COMBINATION),
            (LINKED | 1 << 13 | 1, svc::INVALID_COMBINATION),
            (LINKED | 1 << 1 | 1, svc::INVALID_COMBINATION),
            (LINKED | 1 << 63 | 1, svc::INVALID_COMBINATION),
            (PROCESS | 1, svc::NOT_SUPPORTED),
        ] {
            assert_eq!(set(Name::I0, flags, 0), Err(error), "{flags:#x}");
        }
        assert_eq!(set(Name::I6, 0, 0), Err(svc::NOT_SUPPORTED));
        assert_eq!(
            set(HardwareBreakPointRegisterName(32), 0, 0),
            Err(svc::INVALID_ENUM_VALUE)
        );

        // The value is a handle for the debugger of the process.
        let process = new_process(BITS_64, &CALLS, |_| {});
        let debug = Debug::attach(&process).unwrap();
        let handle = current::process().add_handle(KernelObject::Debug(debug));
        let handle = u64::from(handle.unwrap().0);
        let moved = set(Name::I5, PROCESS | 1 << 22 | 1, handle);
        assert_eq!(moved, Err(svc::INVALID_COMBINATION));
        assert_eq!(set(Name::I5, PROCESS | 1, 5), Err(svc::INVALID_HANDLE));
        assert_eq!(set(Name::I5, PROCESS | 1, handle), Ok(()));
        let control = registers::registers().break_points[5];
        assert_eq!(control, (PROCESS | 1 | RIGHTS, process.id()));

        assert_eq!(set(Name::D3, 3 << 3 | 1, 0x2000), Ok(()));
        let control = registers::registers().watch_points[3];
        assert_eq!(control, (3 << 3 | 1 | LINKED | RIGHTS, 0x2000));
        assert_eq!(set(Name::D4, 1, 0), Err(svc::NOT_SUPPORTED));
        assert_eq!(set(Name::D0, LINKED | 1, 0), Err(svc::INVALID_COMBINATION));
    });
}

#[test]
fn threads_make_single_steps() {
    const SOFTWARE_STEP: u64 = 0x32 << 26;
    let kernel = Kernel::new();
    run_debugger(&kernel, || {
        let process = new_process(BITS_64, &CALLS, |_| {
            assert!(registers::is_stepping());
            let cause = Cause::Synchronous(ExceptionRegisters {
                esr: SOFTWARE_STEP,
                far: 0x6004,
                ..Default::default()
            });
            raise(cause, |registers| registers.pc = 0x6004);
            assert!(!registers::is_stepping());
        });
        let debug = Debug::attach(&process).unwrap();
        take_first_events(&debug);
        debug.continue_process(CONTINUE, &[]).unwrap();
        run_process(&process);
        let id = wait_for_event(&debug).thread_id;
        let step = ThreadContextFlag::SET_SINGLE_STEP;
        debug
            .set_thread_context(id, &Default::default(), step)
            .unwrap();
        debug.continue_process(CONTINUE, &[]).unwrap();
        let info = DebugInfo::Exception {
            address: 0x6004,
            specific: SpecificException::BreakPoint {
                kind: BreakPointType::HARDWARE_INSTRUCTION,
                address: 0,
            },
        };
        assert_eq!(wait_for_event(&debug), Event::new(id, info));
        debug.continue_process(HANDLED, &[]).unwrap();
        debug.terminate_process();
        wait_for_state(&process, ProcessState::TERMINATED);
    });
}
