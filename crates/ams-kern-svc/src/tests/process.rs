// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_kern_arch::user;
use ams_kern_core::scheduler::RunState;
use ams_results::svc;
use ams_svc::SvcId;

use super::*;

const CREATED: u64 = ProcessState::CREATED.0 as u64;
const RUNNING: u64 = ProcessState::RUNNING.0 as u64;
const TERMINATED: u64 = ProcessState::TERMINATED.0 as u64;

#[test]
fn processes_and_their_threads_have_the_same_process_id() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let id = SvcId::GetProcessId;
        let other = Other::new();
        let (event, _) = new_event();
        // The first argument is the output.
        assert_errors(
            id,
            &[
                (&[0, BAD_HANDLE], svc::INVALID_HANDLE),
                (&[0, 0], svc::INVALID_HANDLE),
                (&[0, event], svc::INVALID_HANDLE),
                (&[0, THIS_THREAD], svc::INVALID_HANDLE),
            ],
        );
        let get = |handle| call(id, &[0, handle]).unwrap()[0];
        assert_eq!(get(THIS_PROCESS), current::process().id());
        assert_eq!(
            [other.handle, other.thread].map(get),
            [other.process.id(); 2]
        );
        let debug = add(KernelObject::Debug(Debug::attach(&other.process).unwrap()));
        assert_eq!(get(debug), other.process.id());
        close(debug);
        slab::destroy_closed();
        other.end();
    });
}

#[test]
fn a_32_bit_process_gets_a_process_id_in_two_registers() {
    let kernel = Kernel::new();
    kernel.run(BITS_32, || {
        let id = current::process().id();
        let arguments = [0, THIS_PROCESS, 2, 3, 4, 5, 6, 7];
        let registers = supervisor_call(SvcId::GetProcessId as u8, arguments);
        assert_eq!(registers[1..3], [id & 0xFFFF_FFFF, id >> 32]);
    });
}

#[test]
fn only_debug_mode_shows_all_processes() {
    const LIST: u64 = 0x6030_0000;
    let kernel = Kernel::new();
    user::simulated::map(LIST, 1);
    kernel.run(BITS_64, || {
        let id = SvcId::GetProcessList;
        let other = Other::new();
        assert_errors(
            id,
            &[
                (&[0, TOO_HIGH, u64::MAX], svc::OUT_OF_RANGE),
                (&[0, TOO_HIGH, 0x1000_0000], svc::OUT_OF_RANGE),
                (&[0, TOO_HIGH, 0x0FFF_FFFF], svc::INVALID_POINTER),
                (&[0, TOO_HIGH - 8, 2], svc::INVALID_POINTER),
                (&[0, UNMAPPED, 1], svc::INVALID_POINTER),
            ],
        );
        let ids = [current::process().id(), other.process.id()];
        for (max_count, expected) in [(0, [0; 2]), (1, [ids[0], 0]), (2, ids), (3, ids)] {
            user::simulated::store(LIST, &[0; 24]);
            assert_eq!(call(id, &[0, LIST, max_count]).unwrap()[0], 2);
            let bytes = user::simulated::load(LIST, 24);
            let read = |index: usize| {
                let bytes = &bytes[index * 8..][..8];
                u64::from_le_bytes(bytes.try_into().unwrap())
            };
            assert_eq!([0, 1, 2].map(read), [expected[0], expected[1], 0]);
        }
        kernel::set_settings(Settings::empty());
        assert_errors(id, &[(&[0, TOO_HIGH, u64::MAX], svc::NOT_IMPLEMENTED)]);
        other.end();
    });
    user::simulated::unmap(LIST, 1);
}

#[test]
fn processes_start_and_end() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let start = SvcId::StartProcess;
        let end = SvcId::TerminateProcess;
        let process = new_process(BITS_64, &[], |_| {
            let event = Event::new(&current::process()).unwrap();
            let _ = sync::wait(&[event.key()], Timeout::Forever);
        });
        let handle = add(KernelObject::Process(process.clone()));
        assert_errors(
            start,
            &[
                (&[BAD_HANDLE, 64, 4, u64::MAX], svc::OUT_OF_MEMORY),
                (&[BAD_HANDLE, 64, 4, !0xFFF], svc::INVALID_HANDLE),
                (&[THIS_THREAD, 64, 4, 0], svc::INVALID_HANDLE),
                (&[handle, 64, 4, 0], svc::INVALID_CORE_ID),
                (&[handle, 64, -2_i64 as u64, 0], svc::INVALID_CORE_ID),
                (&[handle, 64, 3, 0], svc::INVALID_PRIORITY),
                (&[handle, 3, 3, 0], svc::INVALID_PRIORITY),
                (&[handle, 44, 3, !0xFFF], svc::OUT_OF_MEMORY),
                (&[THIS_PROCESS, 44, 0, 0], svc::INVALID_STATE),
            ],
        );
        assert_errors(
            end,
            &[
                (&[BAD_HANDLE], svc::INVALID_HANDLE),
                (&[THIS_THREAD], svc::INVALID_HANDLE),
                (&[handle], svc::INVALID_STATE),
            ],
        );
        call(start, &[handle, 44, 0, 0x3001]).unwrap();
        assert_eq!(process.main_stack_size(), 0x4000);
        assert_errors(start, &[(&[handle, 44, 0, 0], svc::INVALID_STATE)]);
        call(end, &[handle]).unwrap();
        assert_eq!(process.state(), ProcessState::TERMINATED);
        call(end, &[handle]).unwrap();
        close(handle);
    });
}

#[test]
fn processes_have_a_state_and_an_exit_tag() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let id = SvcId::GetProcessInfo;
        let process = new_process(BITS_64, &[], |_| {
            let event = Event::new(&current::process()).unwrap();
            let _ = sync::wait(&[event.key()], Timeout::Forever);
        });
        let handle = add(KernelObject::Process(process.clone()));
        assert_errors(
            id,
            &[
                (&[0, BAD_HANDLE, 2], svc::INVALID_HANDLE),
                (&[0, THIS_THREAD, 0], svc::INVALID_HANDLE),
                (&[0, handle, 2], svc::INVALID_ENUM_VALUE),
            ],
        );
        let get = |which| call(id, &[0, handle, which]).unwrap()[0];
        assert_eq!([0, 1].map(get), [CREATED, u64::MAX]);
        run_process(&process);
        assert_eq!(get(0), RUNNING);
        process.terminate(5).unwrap();
        assert_eq!([0, 1].map(get), [TERMINATED, 5]);
        close(handle);
    });
}

#[test]
fn a_process_shows_no_state_while_it_changes() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let process = new_process(BITS_64, &[], |_| {});
        let handle = add(KernelObject::Process(process.clone()));
        let reader = new_thread(30, handle, |handle| {
            call(SvcId::GetProcessInfo, &[0, handle, 0]).unwrap();
        });
        let object: KRef<Thread> = current::process().get(Handle(reader as u32)).unwrap();
        let state = process.lock_state();
        start(reader);
        supervisor_call(SvcId::SleepThread as u8, [1_000_000, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(object.control().status().state(), RunState::Waiting);
        drop(state);
        drop(object);
        join(reader);
        close(handle);
    });
}

#[test]
fn processes_end_themselves_without_an_exit_tag() {
    let kernel = Kernel::new();
    kernel.simulation.test(|| {
        for (id, argument) in [
            (SvcId::ExitProcess, 7),
            (SvcId::TerminateProcess, THIS_PROCESS),
        ] {
            let process = new_process(BITS_64, &all_calls(), move |_| {
                let _ = call(id, &[argument]);
                panic!("the process continues");
            });
            run_process(&process);
            wait_for_end(&process);
            assert_eq!(process.exit_tag(), -1);
            let threads = process
                .resource_limit()
                .accounts()
                .current(Resource::Threads);
            assert_eq!(threads, 0);
        }
    });
}
