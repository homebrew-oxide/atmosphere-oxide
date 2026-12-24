// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Compares reports with those that the original program writes about the same crashes.

mod common;

use std::sync::{Mutex, PoisonError};

use ams_creport::{Crash, CrashReport};
use ams_fatal::aarch64::Register;
use ams_fs_mock::MockFileSystem;
use ams_ncm_types::ProgramId;
use ams_os::set_target_firmware;
use ams_results::{creport, fs, svc};
use ams_sf::TargetFirmware;
use ams_svc_user::simulation::{self, OtherProcess};
use ams_svc_user::{BreakPointType, DebugException, SpecificException};
use common::*;

/// Runs a test with an SD card. The version and the mount table are global, so one test runs at a
/// time.
fn run(firmware: TargetFirmware, test: impl FnOnce(MockFileSystem) + Send) {
    static GLOBALS: Mutex<()> = Mutex::new(());
    let _guard = GLOBALS.lock().unwrap_or_else(PoisonError::into_inner);
    simulation::run(|| {
        set_target_firmware(firmware);
        ams_fs_client::set_enabled_auto_abort(false);
        let files = MockFileSystem::new();
        ams_fs_client::register("sdmc", Box::new(files.clone()), None).unwrap();
        test(files);
        ams_fs_client::unregister("sdmc");
    });
}

/// Compares the text, and returns the rest.
fn check(
    firmware: TargetFirmware,
    process: OtherProcess,
    expected: &str,
    test: impl FnOnce(&Crash, &[u8]) + Send,
) {
    run(firmware, |files| {
        simulation::add_process(process);
        let report = CrashReport::collect(PROCESS).unwrap();
        let crash = report.save(98765);
        let directory = "/atmosphere/crash_reports";
        let log = files.get(&format!("{directory}/00000098765_{PROGRAM:016x}.log"));
        assert_eq!(String::from_utf8(log.unwrap()).unwrap(), expected);
        let dump = format!("{directory}/dumps/00000098765_{PROGRAM:016x}_thread_info.bin");
        test(&crash, &files.get(&dump).unwrap());
        // The process is free again.
        simulation::with_process(PROCESS, |process| assert!(!process.is_debugged()));
    });
}

fn u64_at(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(bytes[offset..][..8].try_into().unwrap())
}

#[test]
fn data_abort_of_the_system() {
    let expected = include_str!("expected/data_abort.log");
    check(
        TargetFirmware::V5_1_0,
        data_abort(),
        expected,
        |crash, dump| {
            assert_eq!(crash.result(), Err(creport::DATA_ABORT));
            assert!(crash.is_fatal(true) && crash.is_fatal(false));

            let context = crash.fatal_context();
            assert_eq!(context.kind, DebugException::DATA_ABORT.0);
            let state = context.aarch64();
            assert_eq!(state.get(Register::X2), Some(0x2222));
            assert_eq!(state.get(Register::Pc), Some(FIRST_MODULE + 0x29C));
            assert_eq!(state.get(Register::PState), None);
            let trace = [FIRST_MODULE + 0x284, SECOND_MODULE + 0x20, 0x1234];
            assert_eq!(state.stack_trace(), trace);
            assert_eq!(state.base_address, FIRST_MODULE);
            assert_eq!(state.program_id(), ProgramId(PROGRAM));

            // The header, then each thread with one byte per entry of the stack trace.
            const THREAD_SIZE: usize = 8 + 0x320 + 8 + 0x100 + 0x21 + 3 * 8 + 0x100 + 8;
            assert_eq!(dump.len(), 0x10 + 2 * THREAD_SIZE + 3);
            assert_eq!(dump[..8], *b"DTI2\x02\0\0\0");
            assert_eq!(u64_at(dump, 8), 0x100);
            let (first, second) = dump[0x10..].split_at(THREAD_SIZE + 3);
            assert_eq!(u64_at(first, 0), 0x100);
            assert_eq!(u64_at(first, 8 + 2 * 8), 0x2222);
            assert_eq!(u64_at(first, 0x328), TLS);
            assert_eq!(first[0x430..0x436], *b"main\0\0");
            assert_eq!(u64_at(first, 0x451), STACK);
            assert_eq!(u64_at(first, 0x459), STACK + STACK_SIZE);
            assert_eq!(u64_at(first, 0x461), STACK + 0x1180);
            assert_eq!(u64_at(first, 0x569), 3);
            assert_eq!(first[0x571..], trace[0].to_le_bytes()[..3]);
            assert_eq!(u64_at(second, 0), 0x101);
            assert_eq!(second[0x430..0x451], [0; 0x21]);
            assert_eq!(u64_at(second, 0x569), 0);
        },
    );
}

#[test]
fn user_break_of_an_application() {
    let expected = include_str!("expected/user_break.log");
    check(
        TargetFirmware::V11_0_0,
        user_break(),
        expected,
        |crash, _| {
            assert_eq!(crash.result().unwrap_err().raw(), 0xE401);
            assert!(crash.is_application() && crash.is_user_break());
            assert!(!crash.is_fatal(false));
        },
    );
}

#[test]
fn undefined_instruction_of_a_32_bit_program() {
    let expected = include_str!("expected/undefined_instruction.log");
    check(
        TargetFirmware::V4_1_0,
        undefined_instruction(),
        expected,
        |crash, _| {
            assert_eq!(crash.result(), Err(creport::UNDEFINED_INSTRUCTION));
            assert!(crash.is_fatal(false) && !crash.is_fatal(true));
            let context = crash.fatal_context();
            assert_eq!(context.aarch64().get(Register::Sp), Some(STACK + 0x1188));
        },
    );
}

#[test]
fn programs_without_a_crash_have_no_report() {
    run(TargetFirmware::CURRENT, |_| {
        assert!(CrashReport::collect(PROCESS).is_none());

        let mut process = data_abort();
        process.crash = None;
        simulation::add_process(process);
        assert!(CrashReport::collect(PROCESS).is_none());
        simulation::with_process(PROCESS, |process| {
            let kind = BreakPointType::HARDWARE_INSTRUCTION;
            let address = FIRST_MODULE;
            crash(
                process,
                address,
                SpecificException::BreakPoint { kind, address },
            );
        });
        assert!(CrashReport::collect(PROCESS).is_none());

        // Another debugger is faster.
        simulation::with_process(PROCESS, |process| process.crash = data_abort().crash);
        let debugger = ams_svc_user::debug_active_process(PROCESS).unwrap();
        assert!(CrashReport::collect(PROCESS).is_none());
        drop(debugger);
        assert!(CrashReport::collect(PROCESS).is_some());
    });
}

#[test]
fn the_error_of_a_user_break_can_be_anything() {
    let result_of = |raw: u32| {
        let mut process = user_break();
        let data = process.bytes(FIRST_MODULE + 0x4040).unwrap();
        put_u32(data, 0, raw);
        process
    };
    run(TargetFirmware::CURRENT, |_| {
        simulation::add_process(result_of(0));
        let report = CrashReport::collect(PROCESS).unwrap();
        assert_eq!(report.save(0).result(), Ok(()));
    });
    run(TargetFirmware::CURRENT, |_| {
        // This is what the report has before it is complete.
        simulation::add_process(result_of(creport::INCOMPLETE_REPORT.raw()));
        assert!(CrashReport::collect(PROCESS).is_none());
    });
    run(TargetFirmware::V4_1_0, |_| {
        simulation::add_process(result_of(svc::BUSY.raw()));
        let report = CrashReport::collect(PROCESS).unwrap();
        assert_eq!(report.save(0).result(), Err(creport::USER_BREAK));
    });
}

#[test]
fn a_broken_sd_card_does_not_matter() {
    run(TargetFirmware::CURRENT, |files| {
        simulation::add_process(data_abort());
        let report = CrashReport::collect(PROCESS).unwrap();
        files.set_failure(Some(fs::SD_CARD_ACCESS_FAILED.into()));
        let crash = report.save(0);
        files.set_failure(None);
        assert_eq!(crash.result(), Err(creport::DATA_ABORT));
        assert_eq!(files.get("/atmosphere/crash_reports"), None);
    });
}
