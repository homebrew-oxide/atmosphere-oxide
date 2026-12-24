// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use std::format;

use ams_pgl::{LaunchFlags, SnapShotDumpType};
use ams_pm::ProcessEvent;
use ams_results::{pgl, pm};
use ams_svc_user::simulation;

use super::console::*;
use crate::Setting;

const DETAILED: LaunchFlags = LaunchFlags::ENABLE_DETAILED_CRASH_REPORT;
const PRODUCTION: LaunchFlags = LaunchFlags::ENABLE_CRASH_REPORT_SCREEN_SHOT_FOR_PRODUCTION;
const DEVELOP: LaunchFlags = LaunchFlags::ENABLE_CRASH_REPORT_SCREEN_SHOT_FOR_DEVELOP;

const CREPORT: &str = "100000000000036";
const DUMPER: &str = "100000000002071";

#[test]
fn settings_give_programs_more_threads() {
    simulation::run(|| {
        new_launcher(|_| ()).expect_calls(&[]);
        let launcher = new_launcher(|console| {
            console.set(Setting::ApplicationExtraThread, true);
            console.set(Setting::SystemExtraThread, false);
        });
        launcher.expect_calls(&["boost application threads"]);
        let launcher = new_launcher(|console| {
            console.set(Setting::ApplicationExtraThread, true);
            console.set(Setting::SystemExtraThread, true);
            console.0.lock().fails = true;
        });
        launcher.expect_calls(&["boost application threads", "boost system threads"]);
    });
}

#[test]
fn a_crash_starts_the_reporter() {
    simulation::run(|| {
        for (flags, is_debug_mode, screen_shot, shares, arguments) in [
            (LaunchFlags::empty(), false, None, true, "1 0 0 0"),
            (PRODUCTION, false, None, true, "1 0 0 0"),
            (DETAILED, false, None, true, "1 1 0 0"),
            (DETAILED | PRODUCTION, false, None, true, "1 1 1 0"),
            (DETAILED | PRODUCTION, false, None, false, "1 1 0 0"),
            (DETAILED | PRODUCTION, false, Some(false), true, "1 1 0 0"),
            (DETAILED | DEVELOP, false, None, true, "1 1 0 0"),
            (DETAILED | DEVELOP, true, Some(true), true, "1 1 1 0"),
        ] {
            let launcher = new_launcher(|console| {
                if let Some(screen_shot) = screen_shot {
                    console.set(Setting::CrashScreenShot, screen_shot);
                }
                let mut state = console.0.lock();
                state.is_debug_mode = is_debug_mode;
                state.shares_error_reports = shares;
            });
            assert_eq!(launcher.launch_program(PROGRAM, 0xFFFF_FFC1, flags), Ok(1));
            launcher.expect_calls(&["launch 10 4 1"]);
            launcher.happens(ProcessEvent::EXCEPTION, 1);
            launcher.expect_calls(&[
                &format!("argument {CREPORT} {arguments}\\x00"),
                &format!("launch {CREPORT} 3 0"),
            ]);
        }
    });
}

#[test]
fn a_crash_of_the_reporter_ends_both() {
    simulation::run(|| {
        let launcher = new_launcher(|_| ());
        // This program is not from the launcher, but gets a report too.
        launcher.happens(ProcessEvent::EXCEPTION, 0x80);
        launcher.expect_calls(&[
            &format!("argument {CREPORT} 128 0 0 0\\x00"),
            &format!("launch {CREPORT} 3 0"),
        ]);
        launcher.happens(ProcessEvent::EXCEPTION, 1);
        launcher.expect_calls(&["terminate 128", "terminate 1"]);

        // Now this number is a program like all others.
        launcher.happens(ProcessEvent::EXCEPTION, 1);
        launcher.expect_calls(&[
            &format!("argument {CREPORT} 1 0 0 0\\x00"),
            &format!("launch {CREPORT} 3 0"),
        ]);

        // Without a reporter nothing remembers the crash.
        launcher.system().0.lock().fails = true;
        launcher.happens(ProcessEvent::EXCEPTION, 0x81);
        launcher.expect_calls(&[&format!("argument {CREPORT} 129 0 0 0\\x00")]);
        launcher.happens(ProcessEvent::EXCEPTION, 2);
        launcher.expect_calls(&["terminate 1", "terminate 2"]);
    });
}

#[test]
fn a_dump_comes_before_the_report() {
    simulation::run(|| {
        let launcher = new_launcher(|console| {
            console.set(Setting::JitDebug, true);
            console.set(Setting::AutoDump, true);
            console.set(Setting::OutputAllLog, true);
        });
        launcher.happens(ProcessEvent::EXCEPTION, 0x80);
        launcher.expect_calls(&["terminate 128"]);

        launcher.launch_program(PROGRAM, 0, DETAILED).unwrap();
        launcher.expect_calls(&["launch 10 4 4"]);
        launcher.happens(ProcessEvent::EXCEPTION, 1);
        launcher.expect_calls(&[
            &format!("argument {DUMPER} D 0000000001 -log 1 -dump 0\\x00"),
            &format!("launch {DUMPER} 3 0"),
        ]);
        launcher.happens(ProcessEvent::EXITED, 0x80);
        launcher.expect_calls(&[]);
        launcher.happens(ProcessEvent::EXITED, 2);
        launcher.expect_calls(&[
            &format!("argument {CREPORT} 1 1 0 1\\x00"),
            &format!("launch {CREPORT} 3 0"),
        ]);

        for (auto, full, dump) in [(false, true, -1), (true, true, 1), (true, false, 0)] {
            launcher.system().set(Setting::AutoDump, auto);
            launcher.system().set(Setting::FullDump, full);
            launcher.happens(ProcessEvent::EXCEPTION, 1);
            let argument = format!("argument {DUMPER} D 0000000001 -log 1 -dump {dump}\\x00");
            assert_eq!(launcher.system().take_calls()[0], argument);
        }
    });
}

#[test]
fn clients_ask_for_dumps_of_the_application() {
    simulation::run(|| {
        let launcher = new_launcher(|_| ());
        let dump =
            |dump_type, argument: &[u8]| launcher.trigger_snap_shot_dumper(dump_type, argument);
        let full = SnapShotDumpType::FULL;
        assert_eq!(dump(full, b"why\0"), Err(pm::PROCESS_NOT_FOUND));

        launcher.launch_program(PROGRAM, 0, DETAILED).unwrap();
        launcher.system().0.lock().application = Some(1);
        launcher.system().take_calls();
        dump(full, b"why\0not").unwrap();
        launcher.expect_calls(&[
            &format!("argument {DUMPER} D 0000000001 \\\"why\\\" -log 0 -dump 1\\x00"),
            &format!("launch {DUMPER} 3 0"),
        ]);
        // Nothing crashed, so there is no report.
        launcher.happens(ProcessEvent::EXITED, 2);
        launcher.expect_calls(&[]);

        launcher.enable_application_all_thread_dump_on_crash(true);
        launcher.system().set(Setting::OutputAllLog, false);
        dump(SnapShotDumpType::NONE, &[b'x'; 2000]).unwrap();
        let argument = &launcher.system().take_calls()[0];
        let text = format!("D 0000000001 \"{}", "x".repeat(799 - 14));
        assert_eq!(
            *argument,
            format!("argument {DUMPER} {}\\x00", text.escape_default())
        );
        launcher.enable_application_all_thread_dump_on_crash(false);
        launcher.system().set(Setting::OutputAllLog, true);
        dump(SnapShotDumpType::AUTO, b"").unwrap();
        let argument = format!("argument {DUMPER} D 0000000001 \\\"\\\" -log 0 -dump 0\\x00");
        assert_eq!(launcher.system().take_calls()[0], argument);

        assert_eq!(dump(SnapShotDumpType(3), b""), Err(pgl::NOT_IMPLEMENTED));
        launcher.expect_calls(&[]);
    });
}

#[test]
fn processes_stay_known_until_they_end() {
    simulation::run(|| {
        let launcher = new_launcher(|_| ());
        // Without an application the switches do nothing.
        launcher.enable_application_crash_report(true);
        assert!(!launcher.is_application_crash_report_enabled());
        assert_eq!(
            launcher.running_application_process_id(),
            Err(pgl::APPLICATION_NOT_RUNNING)
        );

        for id in 1..=0x20 {
            assert!(!launcher.is_running_process(id));
            assert_eq!(launcher.launch_program(PROGRAM, 0, DETAILED), Ok(id));
            assert!(launcher.is_running_process(id));
        }
        launcher.system().take_calls();
        launcher.system().0.lock().application = Some(5);
        assert_eq!(launcher.running_application_process_id(), Ok(5));
        assert!(launcher.is_application_crash_report_enabled());
        launcher.enable_application_crash_report(false);
        assert!(!launcher.is_application_crash_report_enabled());
        launcher.enable_process_crash_report(6, false);
        assert!(!launcher.is_application_crash_report_enabled());
        launcher.enable_process_crash_report(5, true);
        assert!(launcher.is_application_crash_report_enabled());
        launcher.happens(ProcessEvent::EXCEPTION, 6);
        let argument = format!("argument {CREPORT} 6 0 0 0\\x00");
        assert_eq!(launcher.system().take_calls()[0], argument);

        // Only the end makes room for another process.
        launcher.happens(ProcessEvent::DEBUG_BREAK, 5);
        assert!(launcher.is_running_process(5));
        launcher.happens(ProcessEvent::EXITED, 5);
        assert!(!launcher.is_running_process(5));
        assert!(!launcher.is_application_crash_report_enabled());
        launcher.expect_calls(&[]);
        // The reporter has the number 0x21.
        assert_eq!(launcher.launch_program(PROGRAM, 0, DETAILED), Ok(0x22));
    });
}
