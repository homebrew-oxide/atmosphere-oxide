// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use std::vec::Vec;

use ams_ldr::ProgramInfoFlags;
use ams_ncm_types::{ProgramId, ProgramLocation, StorageId};
use ams_pm::{LaunchFlags, ProcessEvent, ProcessEventInfo};
use ams_results::{ncm, pm, svc};
use ams_sf::TargetFirmware;
use ams_svc::{Handle, ProcessState};
use ams_svc_user::{reset_signal, simulation};

use super::console::{Console, Manager, OVERRIDE_STATUS, settle, with_console};
use crate::register_privileged_processes;

const SYSTEM: ProgramInfoFlags = ProgramInfoFlags::SYSTEM_MODULE;
const APPLICATION: ProgramInfoFlags = ProgramInfoFlags::APPLICATION;
const ALLOW_DEBUG: ProgramInfoFlags = ProgramInfoFlags::ALLOW_DEBUG;

/// Returns whether an event was signaled, and clears it.
fn take_signal(event: Handle) -> bool {
    reset_signal(event).is_ok()
}

/// Returns all events that nobody asked for yet.
fn events(manager: &Manager) -> Vec<(ProcessEvent, u64)> {
    let mut events = Vec::new();
    loop {
        let info = manager.process_event_info();
        match info.process_event().unwrap() {
            ProcessEvent::NONE => {
                assert_eq!(info, ProcessEventInfo::new(ProcessEvent::NONE, 0));
                return events;
            }
            event => events.push((event, info.process_id)),
        }
    }
}

#[test]
fn starts_a_program_in_the_right_order() {
    with_console(TargetFirmware::V5_0_0, |console, manager| {
        console.take_log();
        let location = console.add_program(0x10, SYSTEM);
        let id = manager.launch_program(location, LaunchFlags::empty());
        assert_eq!(id, Ok(0x80));
        let expected = [
            "info 0x10",
            "pin 0x10",
            "prepare 0x10 false",
            "create 0x10 1 0",
            "fs register 0x80 0x10 3 [4, 4, 4, 4] [3, 3, 3]",
            "sm register 0x80 0x10 2 [1] [2, 2]",
            "start 44 3 0x4000",
        ];
        assert_eq!(console.take_log(), expected);

        assert_eq!(manager.process_id(ProgramId(0x10)), Ok(0x80));
        assert_eq!(manager.program_id(0x80), Ok(ProgramId(0x10)));
        let (handle, info, status) = manager.process_info(0x80).unwrap();
        assert_ne!(handle, Handle::INVALID);
        assert_eq!((info, status), (location, OVERRIDE_STATUS));
        assert_eq!(manager.start_process(0x80), Err(pm::ALREADY_STARTED));

        assert_eq!(manager.program_id(0x81), Err(pm::PROCESS_NOT_FOUND));
        assert_eq!(manager.start_process(0x81), Err(pm::PROCESS_NOT_FOUND));
        assert_eq!(
            manager.process_id(ProgramId(0x11)),
            Err(pm::PROCESS_NOT_FOUND)
        );
        assert_eq!(manager.application_process_id(), Err(pm::PROCESS_NOT_FOUND));
        let missing = ProgramLocation::new(ProgramId(0x11), StorageId::BUILT_IN_SYSTEM);
        assert_eq!(
            manager.launch_program(missing, LaunchFlags::empty()),
            Err(ncm::CONTENT_META_NOT_FOUND)
        );
    });
}

#[test]
fn chooses_how_the_loader_creates_a_process() {
    let created_with = |firmware, launch_flags| {
        let mut created = None;
        with_console(firmware, |console, manager| {
            let location = console.add_program(0x10, ProgramInfoFlags::APPLET);
            manager.launch_program(location, launch_flags).unwrap();
            let log = console.take_log();
            created = log.into_iter().find(|entry| entry.starts_with("create"));
        });
        created.unwrap()
    };
    let suspended = LaunchFlags::START_SUSPENDED;
    let (old, new) = (TargetFirmware::V1_0_0, TargetFirmware::V2_0_0);
    assert_eq!(created_with(old, LaunchFlags::empty()), "create 0x10 0 2");
    assert_eq!(created_with(new, LaunchFlags::empty()), "create 0x10 1 2");
    assert_eq!(created_with(new, suspended), "create 0x10 0 2");
    let for_debugger = suspended | LaunchFlags::SIGNAL_ON_EXCEPTION | LaunchFlags::DISABLE_ASLR;
    assert_eq!(created_with(new, for_debugger), "create 0x10 3 2");
}

#[test]
fn undoes_a_launch_that_fails() {
    with_console(TargetFirmware::V5_0_0, |console, manager| {
        let location = console.add_program(0x10, APPLICATION);
        console.set_mitm_memory(0x100);
        let handles = simulation::open_handles();
        let launch_without = |name: &'static str| {
            console.take_log();
            console.fail(name);
            let result = manager.launch_program(location, LaunchFlags::empty());
            assert_eq!(result, Err(svc::LIMIT_REACHED));
            console.succeed();
            let log = console.take_log();
            let failed = log.iter().position(|entry| entry.starts_with(name));
            assert_eq!(
                manager.process_id(ProgramId(0x10)),
                Err(pm::PROCESS_NOT_FOUND)
            );
            log[failed.unwrap() + 1..].join(", ")
        };
        assert_eq!(launch_without("info"), "");
        assert_eq!(launch_without("pin"), "");
        assert_eq!(launch_without("prepare"), "unpin 0x10");
        let without_process = "unsafe limit 0, application limit 0 3145728000, unpin 0x10";
        assert_eq!(launch_without("create"), without_process);
        let undo = "fs unregister 0x80, sm unregister 0x80, unpin 0x10";
        assert_eq!(launch_without("fs register"), undo);
        let undo = "fs unregister 0x81, sm unregister 0x81, unpin 0x10";
        assert_eq!(launch_without("sm register"), undo);
        let undo = "fs unregister 0x82, sm unregister 0x82, unpin 0x10";
        assert_eq!(launch_without("start"), undo);
        // The kernel objects for the signals of the three processes belong to the test.
        assert_eq!(simulation::open_handles(), handles + 3);
    });
}

#[test]
fn runs_one_application_at_a_time() {
    with_console(TargetFirmware::V5_0_0, |console, manager| {
        let first = console.add_program(0x10, APPLICATION);
        let second = console.add_program(0x11, APPLICATION);
        let applet = console.add_program(0x12, ProgramInfoFlags::APPLET);
        console.set_mitm_memory(0x100);
        let launch = |location| manager.launch_program(location, LaunchFlags::empty());
        assert_eq!(launch(first), Ok(0x80));
        assert_eq!(console.limit(1, 0), 3000 * 0x10_0000 - 0x100);
        assert_eq!(launch(second), Err(pm::APPLICATION_RUNNING));
        console.set_mitm_memory(0);
        assert_eq!(launch(applet), Ok(0x81));
        assert_eq!(console.limit(1, 0), 3000 * 0x10_0000 - 0x100);
        assert_eq!(manager.application_process_id(), Ok(0x80));

        manager.terminate_program(ProgramId(0x10)).unwrap();
        settle();
        assert_eq!(launch(second), Ok(0x82));
        assert_eq!(console.limit(1, 0), 3000 * 0x10_0000);
    });
}

#[test]
fn forgets_processes_that_end() {
    with_console(TargetFirmware::V5_0_0, |console, manager| {
        let quiet = console.add_program(0x10, SYSTEM);
        let loud = console.add_program(0x11, SYSTEM);
        let handles = simulation::open_handles();
        manager.launch_program(quiet, LaunchFlags::empty()).unwrap();
        for _ in 0..2 {
            manager
                .launch_program(loud, LaunchFlags::SIGNAL_ON_EXIT)
                .unwrap();
        }
        console.take_log();

        manager.terminate_process(0x80).unwrap();
        settle();
        let expected = [
            "terminate",
            "fs unregister 0x80",
            "sm unregister 0x80",
            "unpin 0x10",
        ];
        assert_eq!(console.take_log(), expected);
        assert!(!take_signal(manager.process_event()));
        assert_eq!(manager.terminate_process(0x80), Err(pm::PROCESS_NOT_FOUND));

        console.change(0x82, ProcessState::TERMINATED);
        console.change(0x81, ProcessState::TERMINATED);
        assert!(take_signal(manager.process_event()));
        assert_eq!(manager.program_id(0x81), Err(pm::PROCESS_NOT_FOUND));
        let expected = [(ProcessEvent::EXITED, 0x82), (ProcessEvent::EXITED, 0x81)];
        assert_eq!(events(manager), expected);
        assert_eq!(simulation::open_handles(), handles + 3);
    });
}

#[test]
fn keeps_ended_processes_before_5_0_0() {
    with_console(TargetFirmware::V4_1_0, |console, manager| {
        let location = console.add_program(0x10, SYSTEM);
        manager
            .launch_program(location, LaunchFlags::SIGNAL_ON_EXIT)
            .unwrap();
        manager
            .launch_program(location, LaunchFlags::empty())
            .unwrap();
        assert_eq!(manager.cleanup_process(0x80), Err(pm::NOT_TERMINATED));
        console.change(0x80, ProcessState::TERMINATED);
        console.change(0x81, ProcessState::TERMINATED);
        assert!(take_signal(manager.process_event()));
        for _ in 0..2 {
            let info = manager.process_event_info();
            assert_eq!(info, ProcessEventInfo::new(ProcessEvent::EXITED, 0x80));
        }
        assert_eq!(manager.process_info(0x80).unwrap().0, Handle::INVALID);
        assert_eq!(manager.cleanup_process(0x80), Ok(()));
        assert_eq!(manager.cleanup_process(0x80), Err(pm::PROCESS_NOT_FOUND));
        assert_eq!(manager.cleanup_process(0x81), Err(pm::PROCESS_NOT_FOUND));
        assert!(events(manager).is_empty());
    });
}

#[test]
fn reports_starts_only_of_programs_for_debugging() {
    with_console(TargetFirmware::V5_0_0, |console, manager| {
        let flags = LaunchFlags::SIGNAL_ON_START | LaunchFlags::START_SUSPENDED;
        let normal = console.add_program(0x10, SYSTEM);
        let debuggable = console.add_program(0x11, ALLOW_DEBUG);
        for location in [normal, debuggable] {
            let id = manager.launch_program(location, flags).unwrap();
            settle();
            assert!(events(manager).is_empty());
            manager.start_process(id).unwrap();
            settle();
        }
        assert!(take_signal(manager.process_event()));
        assert_eq!(events(manager), [(ProcessEvent::STARTED, 0x81)]);

        // Only the first start counts.
        console.change(0x81, ProcessState::RUNNING);
        assert!(events(manager).is_empty());
    });
}

#[test]
fn reports_exceptions_once() {
    with_console(TargetFirmware::V5_0_0, |console, manager| {
        let location = console.add_program(0x10, SYSTEM);
        for _ in 0..3 {
            manager
                .launch_program(location, LaunchFlags::empty())
                .unwrap();
        }
        let waiting = |count| {
            let mut ids = Vec::new();
            let written = manager.processes_with_exception(count, |index, id| {
                assert_eq!(index, ids.len());
                ids.push(id);
            });
            assert_eq!(written, ids.len());
            ids
        };

        console.change(0x80, ProcessState::CRASHED);
        console.change(0x82, ProcessState::CRASHED);
        assert_eq!(waiting(8), [0x80, 0x82]);
        assert_eq!(waiting(1), [0x80]);
        assert!(waiting(0).is_empty());
        console.change(0x80, ProcessState::CRASHED);
        let expected = [
            (ProcessEvent::EXCEPTION, 0x80),
            (ProcessEvent::EXCEPTION, 0x82),
        ];
        assert_eq!(events(manager), expected);

        // A debugger takes over, and later the program crashes again.
        console.change(0x80, ProcessState::DEBUG_BREAK);
        assert_eq!(waiting(8), [0x82]);
        console.change(0x80, ProcessState::CRASHED);
        assert!(events(manager).is_empty());
        console.change(0x80, ProcessState::RUNNING_ATTACHED);
        console.change(0x80, ProcessState::CRASHED);
        manager.clear_exception_occurred(0x80).unwrap();
        assert!(events(manager).is_empty());
        assert_eq!(waiting(8), [0x80, 0x82]);
    });
}

#[test]
fn reports_what_a_debugger_does() {
    with_console(TargetFirmware::V5_0_0, |console, manager| {
        let location = console.add_program(0x10, ALLOW_DEBUG);
        let flags = LaunchFlags::SIGNAL_ON_DEBUG_EVENT | LaunchFlags::SIGNAL_ON_START;
        manager.launch_program(location, flags).unwrap();
        settle();
        // The start counts as a debug event then.
        assert_eq!(events(manager), [(ProcessEvent::DEBUG_RUNNING, 0x80)]);
        console.change(0x80, ProcessState::DEBUG_BREAK);
        assert_eq!(events(manager), [(ProcessEvent::DEBUG_BREAK, 0x80)]);
        console.change(0x80, ProcessState::DEBUG_BREAK);
        console.change(0x80, ProcessState::RUNNING_ATTACHED);
        assert_eq!(events(manager), [(ProcessEvent::DEBUG_RUNNING, 0x80)]);
        assert!(take_signal(manager.process_event()));

        console.change(0x80, ProcessState::TERMINATING);
        assert!(!take_signal(manager.process_event()));
    });
}

#[test]
fn stops_programs_for_a_debugger() {
    with_console(TargetFirmware::V6_0_0, |console, manager| {
        let application = console.add_program(0x10, APPLICATION);
        let system = console.add_program(0x11, SYSTEM);
        let launch = |location| {
            console.take_log();
            let id = manager
                .launch_program(location, LaunchFlags::empty())
                .unwrap();
            let is_started = console
                .take_log()
                .iter()
                .any(|entry| entry == "start 44 3 0x4000");
            (id, is_started)
        };

        let hook = manager.hook_to_create_process(ProgramId(0x11)).unwrap();
        let other = manager.hook_to_create_process(ProgramId(0x12));
        assert_eq!(other, Err(pm::DEBUG_HOOK_IN_USE));
        let application_hook = manager.hook_to_create_application_process().unwrap();
        let other = manager.hook_to_create_application_process();
        assert_eq!(other, Err(pm::DEBUG_HOOK_IN_USE));

        assert_eq!(launch(application), (0x80, false));
        assert!(!take_signal(hook) && take_signal(application_hook));
        assert_eq!(launch(system), (0x81, false));
        assert!(take_signal(hook) && !take_signal(application_hook));
        assert_eq!(launch(system), (0x82, true));

        manager.start_process(0x81).unwrap();
        assert_eq!(console.take_log(), ["info 0x11", "start 44 3 0x4000"]);
        assert_eq!(manager.start_process(0x81), Err(pm::ALREADY_STARTED));

        manager.hook_to_create_process(ProgramId(0x11)).unwrap();
        manager.hook_to_create_application_process().unwrap();
        manager.clear_hook(2);
        assert_eq!(launch(system), (0x83, false));
        manager.hook_to_create_process(ProgramId(0x11)).unwrap();
        manager.hook_to_create_application_process().unwrap();
        manager.clear_hook(1);
        assert_eq!(launch(system), (0x84, true));
        let other = manager.hook_to_create_application_process();
        assert_eq!(other, Err(pm::DEBUG_HOOK_IN_USE));
    });
}

fn boot(firmware: TargetFirmware, test: impl Fn(&Console, &'static Manager)) {
    with_console(firmware, |console, manager| {
        for id in [0x21, 0x1D, 0xA, 9, 0x1A, 6, 8] {
            console.add_program(0x0100_0000_0000_0000 + id, SYSTEM);
        }
        console.set_boot_mode(true, true);
        console.take_log();
        test(console, manager);
    });
}

#[test]
fn starts_the_first_programs_once() {
    boot(TargetFirmware::V22_0_0, |console, manager| {
        let event = manager.boot_finished_event();
        manager.notify_boot_finished();
        let log = console.take_log();
        assert_eq!(log[..2], ["ask verification", "disable verification"]);
        let starts = log.iter().filter(|entry| entry.starts_with("start"));
        assert_eq!(starts.count(), 7);
        assert_eq!(
            manager.program_id(0x86),
            Ok(ProgramId(0x0100_0000_0000_0008))
        );
        assert!(take_signal(event));

        manager.notify_boot_finished();
        assert!(console.take_log().is_empty());
        assert!(!take_signal(event));
    });
    boot(TargetFirmware::V23_0_0, |console, manager| {
        manager.notify_boot_finished();
        assert_eq!(console.take_log()[0], "info 0x100000000000021");
    });
}

#[test]
#[should_panic(expected = "not in recovery mode")]
fn has_no_event_for_the_boot_in_normal_mode() {
    with_console(TargetFirmware::V8_0_0, |_, manager| {
        manager.boot_finished_event();
    });
}

#[test]
fn gives_the_programs_of_the_kernel_all_permissions() {
    simulation::run(|| {
        simulation::set_info(ams_svc::InfoType::PROGRAM_ID, 0, 0x0100_0000_0000_0003);
        let console = Console::default();
        // Old versions do not know all of these processes.
        console.fail("fs unregister");
        register_privileged_processes(&console, &console);
        let log = console.take_log();
        assert_eq!(log.len(), 8);
        assert_eq!(log[0], "fs unregister 0x7");
        assert!(
            log[1].starts_with("fs register 0x7 0x7 3 [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 128, 28")
        );
        assert_eq!(
            log[3],
            "sm register 0x7 0x700 0 [128, 42, 0, 42] [128, 42, 0, 42]"
        );
        assert!(log[5].starts_with("fs register 0x51 0x51 3 [1, 0, 0, 0"));
        assert!(log[7].starts_with("sm register 0x51 0x100000000000003 0 "));
    });
}
