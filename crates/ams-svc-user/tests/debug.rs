// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Checks that debuggers see other processes in the simulation as the real kernel shows them.

#![cfg(not(target_os = "horizon"))]

use ams_results::svc;
use ams_svc_user::aarch64::ThreadContext;
use ams_svc_user::simulation::{
    DebugRegisters, OtherMemory, OtherProcess, OtherThread, Program, add_process, process_handle,
    run, with_process,
};
use ams_svc_user::*;

const ID: u64 = 0x86;
const CODE: u64 = 0x800_0000;
const DATA: u64 = 0x900_0000;

/// Each thread adds one to its program counter and stops at breakpoints.
struct Counter;

impl Program for Counter {
    fn run(&mut self, process: &mut OtherProcess, registers: &DebugRegisters) {
        for index in 0..process.threads.len() {
            let thread = &mut process.threads[index];
            if thread.is_suspended() {
                continue;
            }
            thread.context.pc += 4;
            let (id, core, pc) = (thread.id, thread.core, thread.context.pc);
            let store = DATA + pc - CODE..DATA + pc - CODE + 4;
            let kind = if registers.breaks_at(core, process.id, pc) {
                BreakPointType::HARDWARE_INSTRUCTION
            } else if registers.watches(core, process.id, store, true) {
                BreakPointType::HARDWARE_DATA
            } else {
                continue;
            };
            process.raise(id, pc, SpecificException::BreakPoint { kind, address: 0 });
        }
    }
}

fn process() -> OtherProcess {
    let mut process = OtherProcess::new(ID, 0x0100_0000_0000_1234, "counter").with_program(Counter);
    for (id, core) in [(0x100, 0), (0x101, 3)] {
        let context = ThreadContext {
            pc: CODE,
            sp: 0x1000,
            ..ThreadContext::default()
        };
        let mut thread = OtherThread::new(id, 0x5000 + id * 0x200, context);
        thread.core = core;
        process.threads.push(thread);
    }
    process.memory = vec![
        OtherMemory::new(
            CODE,
            MemoryState::CODE,
            MemoryPermission::READ_EXECUTE,
            vec![1; 0x2000],
        ),
        OtherMemory::new(
            CODE + 0x2000,
            MemoryState::CODE_DATA,
            MemoryPermission::READ_WRITE,
            vec![2; 0x1000],
        ),
        OtherMemory::new(
            DATA,
            MemoryState::NORMAL,
            MemoryPermission::READ,
            vec![3; 0x1000],
        ),
    ];
    process
}

fn events(debug: Handle) -> Vec<(u64, DebugInfo)> {
    let next = || debug_event(debug).ok();
    std::iter::from_fn(next)
        .map(|event| (event.thread_id, event.info().unwrap()))
        .collect()
}

const CONTINUE: ContinueFlag = ContinueFlag::EXCEPTION_HANDLED
    .union(ContinueFlag::ENABLE_EXCEPTION_EVENT)
    .union(ContinueFlag::CONTINUE_ALL);

fn exception(address: u64, specific: SpecificException) -> DebugInfo {
    DebugInfo::Exception { address, specific }
}

#[test]
fn attaching_reports_the_process_and_stops_it() {
    run(|| {
        add_process(process());
        assert_eq!(debug_active_process(1).err(), Some(svc::INVALID_PROCESS_ID));
        assert_eq!(
            debug_active_process(simulation::PROCESS_ID).err(),
            Some(svc::INVALID_STATE)
        );

        let debug = debug_active_process(ID).unwrap();
        assert_eq!(debug_active_process(ID).err(), Some(svc::BUSY));
        assert_eq!(process_id(debug.raw()), Ok(ID));
        assert_eq!(wait_synchronization_single(debug.raw(), 0), Ok(()));
        assert_eq!(
            continue_debug_event(debug.raw(), CONTINUE, &[]),
            Err(svc::BUSY)
        );

        let attached = SpecificException::Other {
            kind: DebugException::DEBUGGER_ATTACHED,
            raw: 0,
        };
        let events = events(debug.raw());
        assert!(matches!(
            events[0],
            (0, DebugInfo::CreateProcess { process_id: ID, .. })
        ));
        assert_eq!(
            events[1..],
            [
                (
                    0x100,
                    DebugInfo::CreateThread {
                        thread_id: 0x100,
                        tls_address: 0x2_5000
                    }
                ),
                (
                    0x101,
                    DebugInfo::CreateThread {
                        thread_id: 0x101,
                        tls_address: 0x2_5200
                    }
                ),
                (0, exception(0, attached)),
            ]
        );
        assert_eq!(debug_event(debug.raw()).err(), Some(svc::NO_EVENT));
        assert_eq!(
            wait_synchronization_single(debug.raw(), 0),
            Err(svc::TIMED_OUT)
        );

        let mut ids = [0; 3];
        assert_eq!(process_list(&mut ids), Ok(2));
        assert_eq!(ids, [simulation::PROCESS_ID, ID, 0]);
        assert_eq!(thread_list(&mut ids[..1], debug.raw()), Ok(2));
        assert_eq!(ids[0], 0x100);

        drop(debug);
        with_process(ID, |process| {
            assert!(!process.is_debugged());
            assert_eq!(process.threads[0].context.pc, CODE + 4);
        });
    });
}

#[test]
fn registers_need_a_stopped_thread() {
    run(|| {
        add_process(process());
        let debug = debug_active_process(ID).unwrap();
        let debug = debug.raw();
        events(debug);

        let context = debug_thread_context(debug, 0x100, ThreadContextFlag::CONTROL).unwrap();
        assert_eq!((context.pc, context.sp), (CODE, 0x1000));
        let context = debug_thread_context(debug, 0x100, ThreadContextFlag::GENERAL).unwrap();
        assert_eq!((context.pc, context.sp), (0, 0));
        let all = ThreadContextFlag::ALL;
        assert_eq!(
            debug_thread_context(debug, 5, all).err(),
            Some(svc::INVALID_ID)
        );

        let mut context = debug_thread_context(debug, 0x101, all).unwrap();
        context.r[3] = 7;
        context.pc = CODE + 0x100;
        // SAFETY: It is another process.
        unsafe { set_debug_thread_context(debug, 0x101, &context, ThreadContextFlag::GENERAL) }
            .unwrap();
        let changed = debug_thread_context(debug, 0x101, all).unwrap();
        assert_eq!((changed.r[3], changed.pc), (7, CODE));

        // Only the second thread goes on.
        let flags = ContinueFlag::EXCEPTION_HANDLED | ContinueFlag::CONTINUE_OTHERS;
        continue_debug_event(debug, flags, &[0x100]).unwrap();
        assert_eq!(
            debug_thread_context(debug, 0x101, all).err(),
            Some(svc::INVALID_STATE)
        );
        assert_eq!(debug_thread_context(debug, 0x100, all).unwrap().pc, CODE);
        let state = |id| debug_thread_param(debug, id, DebugThreadParam::STATE).unwrap();
        assert_eq!((state(0x100), state(0x101)), ((1, 1), (1, 0)));

        break_debug_process(debug).unwrap();
        let active_thread_ids = [u64::MAX, u64::MAX, u64::MAX, 0x101];
        let broken = SpecificException::DebuggerBreak { active_thread_ids };
        assert_eq!(events(debug), [(0, exception(0, broken))]);
        assert_eq!(
            debug_thread_context(debug, 0x101, all).unwrap().pc,
            CODE + 4
        );

        let both = ContinueFlag::CONTINUE_ALL | ContinueFlag::CONTINUE_OTHERS;
        assert_eq!(
            continue_debug_event(debug, both, &[]),
            Err(svc::INVALID_ENUM_VALUE)
        );
        assert_eq!(
            continue_debug_event(debug, flags, &[0; 0x61]),
            Err(svc::OUT_OF_RANGE)
        );
    });
}

#[test]
fn memory_is_there_or_not() {
    run(|| {
        add_process(process());
        let debug = debug_active_process(ID).unwrap();
        let debug = debug.raw();

        let query = |address| {
            let info = query_debug_process_memory(debug, address).unwrap().0;
            (info.base_address, info.size, info.state)
        };
        assert_eq!(query(0), (0, CODE, MemoryState::FREE));
        assert_eq!(query(CODE + 0x1234), (CODE, 0x2000, MemoryState::CODE));
        assert_eq!(
            query(CODE + 0x3000),
            (CODE + 0x3000, DATA - CODE - 0x3000, MemoryState::FREE)
        );
        assert_eq!(
            query(1 << 39),
            (
                1 << 39,
                (1_u64 << 39).wrapping_neg(),
                MemoryState::INACCESSIBLE
            )
        );

        let mut bytes = [0; 4];
        read_debug_process_memory(&mut bytes, debug, CODE + 0x1FFE).unwrap();
        assert_eq!(bytes, [1, 1, 2, 2]);
        let read = |bytes: &mut [u8], address| read_debug_process_memory(bytes, debug, address);
        assert_eq!(read(&mut [], CODE), Err(svc::INVALID_SIZE));
        assert_eq!(
            read(&mut bytes, CODE + 0x2FFE),
            Err(svc::INVALID_CURRENT_MEMORY)
        );
        assert_eq!(read(&mut bytes, u64::MAX), Err(svc::INVALID_CURRENT_MEMORY));

        // SAFETY: It is another process.
        let write = |address| unsafe { write_debug_process_memory(debug, &[9, 8], address) };
        assert_eq!(write(CODE + 1), Ok(()));
        assert_eq!(write(DATA), Err(svc::INVALID_CURRENT_MEMORY));
        assert_eq!(
            with_process(ID, |p| p.bytes(CODE).unwrap()[..4].to_vec()),
            [1, 9, 8, 1]
        );
    });
}

fn set_register(which: u32, flags: u64, value: u64) -> Result {
    let which = HardwareBreakPointRegisterName(which);
    // SAFETY: The registers are simulated.
    unsafe { set_hardware_break_point(which, flags, value) }
}

#[test]
fn breakpoint_registers_belong_to_a_core_and_a_process() {
    const CONTEXT: u64 = 3 << 20 | 0xF << 5 | 1;
    const ADDRESS: u64 = 1 << 20 | 4 << 16 | 0xF << 5 | 1;
    const STORE: u64 = 4 << 16 | 0xFF << 5 | 2 << 3 | 1;

    run(|| {
        add_process(process());
        let debug = debug_active_process(ID).unwrap();
        events(debug.raw());
        let handle = debug.raw().0.into();

        assert_eq!(set_register(6, 0, 0), Err(svc::NOT_SUPPORTED));
        assert_eq!(set_register(20, 0, 0), Err(svc::NOT_SUPPORTED));
        assert_eq!(set_register(32, 0, 0), Err(svc::INVALID_ENUM_VALUE));
        assert_eq!(set_register(3, CONTEXT, handle), Err(svc::NOT_SUPPORTED));
        assert_eq!(set_register(4, CONTEXT, 5), Err(svc::INVALID_HANDLE));
        assert_eq!(set_register(0, 1, CODE), Err(svc::INVALID_COMBINATION));

        // The first thread runs on core 0, the second one on core 3.
        set_register(4, CONTEXT, handle).unwrap();
        set_register(0, ADDRESS, CODE + 4).unwrap();
        set_thread_core_mask(Handle::CURRENT_THREAD, 3, 8).unwrap();
        assert_eq!(current_processor_number(), 3);
        set_register(4, CONTEXT, handle).unwrap();
        set_register(16, STORE, DATA + 8).unwrap();

        let hit = |kind, thread, address| {
            let specific = SpecificException::BreakPoint { kind, address: 0 };
            vec![(thread, exception(address, specific))]
        };
        continue_debug_event(debug.raw(), CONTINUE, &[]).unwrap();
        let expected = hit(BreakPointType::HARDWARE_INSTRUCTION, 0x100, CODE + 4);
        assert_eq!(events(debug.raw()), expected);
        continue_debug_event(debug.raw(), CONTINUE, &[]).unwrap();
        assert_eq!(events(debug.raw()), []);
        continue_debug_event(debug.raw(), CONTINUE, &[]).unwrap();
        let expected = hit(BreakPointType::HARDWARE_DATA, 0x101, CODE + 8);
        assert_eq!(events(debug.raw()), expected);
    });
}

#[test]
fn an_ended_process_only_has_events() {
    run(|| {
        add_process(process());
        let debug = debug_active_process(ID).unwrap();
        let debug = debug.raw();
        let process = process_handle(ID);
        events(debug);
        assert_eq!(
            wait_synchronization_single(process.raw(), 0),
            Err(svc::TIMED_OUT)
        );

        terminate_debug_process(debug).unwrap();
        assert_eq!(wait_synchronization_single(process.raw(), 0), Ok(()));
        let reason = ProcessExitReason::TERMINATE_PROCESS;
        assert_eq!(events(debug), [(0, DebugInfo::ExitProcess { reason })]);
        assert_eq!(wait_synchronization_single(debug, 0), Ok(()));
        assert_eq!(
            continue_debug_event(debug, CONTINUE, &[]),
            Err(svc::PROCESS_TERMINATED)
        );
        assert_eq!(break_debug_process(debug), Err(svc::PROCESS_TERMINATED));
        assert_eq!(terminate_debug_process(debug), Ok(()));
        assert_eq!(process_list(&mut []), Ok(1));
    });
}
