// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the service finds in a process that crashed.

mod common;

use std::panic::{AssertUnwindSafe, catch_unwind};

use ams_fatal::{Architecture, IService, Policy, aarch64};
use ams_fatal_server::Crash;
use ams_results::Error;
use ams_sf::{ClientProcessId, TargetFirmware};
use ams_svc_user::simulation::{OtherProcess, add_process, with_process};
use ams_svc_user::{CreateProcessParameterFlag, ThreadState};
use common::*;
use nx_mock::Mock;
use nx_services::fatal;
use nx_sf::ResultCode;

/// Returns what libnx sends to report an error.
fn message(error: Error, has_registers: bool) -> [u8; 0x100] {
    let mock = Mock::new();
    let services = connect(&mock, TargetFirmware::CURRENT);
    let error = ResultCode::from_raw(error.raw());
    let registers = fatal::CpuContext::default();
    let policy = fatal::Policy::ERROR_SCREEN;
    let throw = || match has_registers {
        true => fatal::throw_with_context(&services, error, policy, Some(&registers)),
        false => fatal::throw_with_policy(&services, error, policy),
    };
    // The program does not go on.
    assert!(catch_unwind(AssertUnwindSafe(throw)).is_err());
    let requests = mock.requests();
    let is_report = |request: &&nx_mock::Request| !request.inputs.is_empty() == has_registers;
    let is_command = |request: &&nx_mock::Request| {
        !request.is_control() && !request.is_close() && matches!(request.command(), 1 | 2)
    };
    let mut reports = requests.iter().filter(is_command).filter(is_report);
    reports.next_back().unwrap().message
}

/// Reports the error of a process and returns what the service found out.
fn throw(version: TargetFirmware, process: OtherProcess) -> Crash {
    run(version, || {
        add_process(process);
        let service = service(config());
        let client = ClientProcessId(CRASHED);
        let result = service.throw_fatal_with_policy(Err(error()), client, Policy::ERROR_SCREEN);
        assert_eq!(result, Ok(()));
        // The process can go on.
        assert!(!with_process(CRASHED, |process| process.is_debugged()));
        service.system().incident().crash
    })
}

#[test]
fn finds_the_thread_that_waits_for_an_answer() {
    for has_registers in [false, true] {
        let crash = throw(
            TargetFirmware::CURRENT,
            crashed_process(&message(error(), has_registers)),
        );
        assert_eq!(crash.process_name(), b"crashy");
        assert_eq!(crash.program_id, CRASHED_PROGRAM);

        let context = crash.cpu_context.aarch64();
        assert_eq!(crash.cpu_context.architecture, Architecture::AARCH64);
        let registers = [
            (aarch64::Register::Fp, STACK + 0x800),
            (aarch64::Register::Lr, CODE + 0x3100),
            (aarch64::Register::Sp, STACK + 0x7C0),
            (aarch64::Register::Pc, CALL),
        ];
        for (register, value) in registers {
            assert_eq!(context.get(register), Some(value));
        }
        assert_eq!(context.get(aarch64::Register::X0), None);
        let callers: Vec<u64> = (0..5).map(|index| CODE + 0x1000 + index * 0x10).collect();
        assert_eq!(context.stack_trace(), callers);
        assert_eq!(context.base_address, CODE);

        assert_eq!(crash.stack_dump_address, STACK + 0x7C0);
        assert_eq!(crash.stack_dump_size, 0x100);
        assert_eq!(crash.stack_dump[..4], [0xC0, 0xC1, 0xC2, 0xC3]);
        assert_eq!(crash.tls_address, TLS + 0x200);
        assert_eq!(crash.tls_dump, message(error(), has_registers));
    }
}

/// Checks that only the name of the process is known.
fn assert_has_no_thread(crash: &Crash) {
    assert_eq!(crash.process_name(), b"crashy");
    assert_eq!(crash.cpu_context.aarch64().register_set_flags, 0);
    assert_eq!((crash.stack_dump_size, crash.tls_address), (0, 0));
    // The service made room for a whole trace before.
    assert_eq!(crash.cpu_context.aarch64().stack_trace(), [0; 32]);
}

#[test]
fn other_threads_do_not_count() {
    let other_error = message(ams_results::fs::TARGET_LOCKED, false);
    let mut no_error = message(error(), false);
    no_error[0] = 5;
    let mut no_process_id = message(error(), false);
    no_process_id[8] &= !1;
    for message in [other_error, no_error, no_process_id, [0; 0x100]] {
        let crash = throw(TargetFirmware::CURRENT, crashed_process(&message));
        assert_has_no_thread(&crash);
    }

    let message = message(error(), false);
    let mut stopped = crashed_process(&message);
    stopped.threads[1].state = ThreadState::INITIALIZING;
    assert_has_no_thread(&throw(TargetFirmware::CURRENT, stopped));
    let mut waiting = crashed_process(&message);
    waiting.threads[1].state = ThreadState::WAITING;
    let crash = throw(TargetFirmware::CURRENT, waiting);
    assert_eq!(crash.cpu_context.aarch64().base_address, CODE);
}

#[test]
fn takes_as_much_of_the_stack_as_there_is() {
    let mut process = crashed_process(&message(error(), false));
    process.threads[1].context.sp = STACK + 0xFE0;
    process.threads[1].context.fp = STACK + 0x808;
    let crash = throw(TargetFirmware::CURRENT, process);
    assert_eq!(crash.stack_dump_size, 0x20);
    assert_eq!(crash.stack_dump[0x1F], 0xFF);
    // The frame pointer has no valid alignment.
    assert_eq!(crash.cpu_context.aarch64().stack_trace(), []);

    let mut process = crashed_process(&message(error(), false));
    process.threads[1].context.sp = 0x1000;
    let crash = throw(TargetFirmware::CURRENT, process);
    assert_eq!((crash.stack_dump_size, crash.stack_dump_address), (0, 0));
}

#[test]
fn nothing_but_the_name_is_known_about_32_bit_processes() {
    let mut process = crashed_process(&message(error(), false));
    process.flags -= CreateProcessParameterFlag::IS_64_BIT;
    let crash = throw(TargetFirmware::CURRENT, process);
    assert_eq!(crash.process_name(), b"crashy");
    assert_eq!(crash.cpu_context.architecture, Architecture::AARCH32);
    assert_eq!(crash.cpu_context.aarch32().register_set_flags, 0);
    assert_eq!(crash.tls_address, 0);
}

#[test]
fn the_first_version_has_no_debugger() {
    let process = crashed_process(&message(error(), false));
    let crash = throw(TargetFirmware::V1_0_0, process);
    assert_eq!(crash.process_name(), b"");
    assert_eq!(crash.program_id, CRASHED_PROGRAM);
}
