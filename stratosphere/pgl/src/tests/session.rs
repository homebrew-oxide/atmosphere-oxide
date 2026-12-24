// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The service over real sessions, with the client of `ams-pgl`.

use std::boxed::Box;
use std::vec::Vec;

use ams_common::TargetFirmware;
use ams_ncm_types::ProgramId;
use ams_os::thread::{ThreadOptions, ThreadStorage};
use ams_pgl::{EventObserver, LaunchFlags, Shell, SnapShotDumpType, cmif, tipc};
use ams_pm::{ProcessEvent, ProcessEventInfo};
use ams_results::{pgl, sf};
use ams_sf::{Object, ServerManager, Session, TipcServer, TipcSession};
use ams_svc_user::simulation;

use super::console::*;
use super::packages::add_package;
use crate::{Launcher, ShellService, limits};

fn shared<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

fn new_service(
    connect: fn(Object<dyn tipc::IEventObserver>) -> ams_results::Result<ams_svc_user::OwnedHandle>,
) -> &'static ShellService<Console> {
    shared(ShellService {
        launcher: new_launcher(add_package),
        observers: shared(ams_sf::ObjectPool::new()),
        connect,
    })
}

/// Uses every command that both protocols have.
fn use_service(shell: &Shell, launcher: &Launcher<Console>) {
    let observer = shell.create_shell_event().unwrap();
    let event = observer.shell_event().unwrap();
    assert_eq!(observer.shell_event_info(), Err(pgl::NOT_AVAILABLE));

    let flags = LaunchFlags::ENABLE_DETAILED_CRASH_REPORT;
    assert_eq!(shell.launch_program(PROGRAM, 3, flags), Ok(1));
    assert_eq!(shell.is_running_process(1), Ok(true));
    assert_eq!(shell.is_running_process(2), Ok(false));
    assert_eq!(
        shell.running_application_process_id(),
        Err(pgl::APPLICATION_NOT_RUNNING)
    );
    launcher.system().0.lock().application = Some(1);
    assert_eq!(shell.running_application_process_id(), Ok(1));
    assert_eq!(shell.is_application_crash_report_enabled(), Ok(true));
    shell.enable_application_crash_report(false).unwrap();
    assert_eq!(shell.is_application_crash_report_enabled(), Ok(false));
    shell
        .enable_application_all_thread_dump_on_crash(true)
        .unwrap();
    shell.boost_system_memory_resource_limit(0x1000).unwrap();
    shell.terminate_process(1).unwrap();
    launcher.expect_calls(&["launch 10 4 3", "boost memory 1000", "terminate 1"]);

    let property = shell.host_program_launch_property(c"@Host:/a.nsp").unwrap();
    assert_eq!(property.id_offset, 1);
    assert_eq!(shell.launch_program_from_host(c"@Host:/a.nsp", 0), Ok(2));
    launcher.system().take_calls();

    // A client that does not ask for the events only gets the first ones.
    let late = shell.create_shell_event().unwrap();
    assert!(!event.try_wait());
    launcher.happens(ProcessEvent::STARTED, 3);
    assert!(!event.try_wait());
    launcher.happens(ProcessEvent::STARTED, 1);
    assert!(event.try_wait());
    let started = ProcessEventInfo::new(ProcessEvent::STARTED, 1);
    assert_eq!(observer.shell_event_info(), Ok(started));
    assert_eq!(observer.shell_event_info(), Err(pgl::NOT_AVAILABLE));
    for _ in 0..0x20 {
        launcher.happens(ProcessEvent::DEBUG_RUNNING, 2);
    }
    launcher.happens(ProcessEvent::EXITED, 1);
    let events = |observer: &EventObserver| {
        let events = core::iter::from_fn(|| observer.shell_event_info().ok());
        events
            .map(|info| (info.process_event().unwrap(), info.process_id))
            .collect::<Vec<_>>()
    };
    let running = [(ProcessEvent::DEBUG_RUNNING, 2); 0x20];
    assert_eq!(events(&observer), running);
    let mut expected = std::vec![(ProcessEvent::STARTED, 1)];
    expected.extend_from_slice(&running[1..]);
    assert_eq!(events(&late), expected);

    // Clients that are gone make room for new ones.
    let mut observers: Vec<_> = (2..limits::OBSERVERS)
        .map(|_| shell.create_shell_event().unwrap())
        .collect();
    let result = shell.create_shell_event();
    assert_eq!(result.unwrap_err(), pgl::OUT_OF_MEMORY);
    drop(observers.pop());
    let deadline = 1000;
    let created = (0..deadline).find_map(|_| shell.create_shell_event().ok());
    created.unwrap();
}

#[test]
fn serves_versions_before_12() {
    simulation::run(|| {
        ams_os::set_target_firmware(TargetFirmware::V11_0_0);
        let service = new_service(|_| unreachable!());
        let server: &'static ServerManager<0, { limits::SESSIONS }> = shared(ServerManager::new());
        let storage = shared(ThreadStorage::<0x8000>::new());
        let thread = storage.spawn(&ThreadOptions::new("server", 21), || server.run());

        let object = Object::<dyn cmif::IShellInterface>::from_static(service);
        let session = Session::new(server.connect(object).unwrap()).unwrap();
        let client = cmif::ShellInterfaceClient::from(session.try_clone().unwrap());
        let shell = Shell::Cmif(session.into());
        use_service(&shell, service.launcher);

        launcher_dumps(&shell, service.launcher);
        assert_eq!(client.command_21(1, &[], &[]), Err(pgl::NOT_IMPLEMENTED));
        assert_eq!(
            shell.process_id(ProgramId(1)),
            Err(sf::cmif::UNKNOWN_COMMAND_ID)
        );
        drop((shell, client));
        server.request_stop();
        thread.unwrap().join();
    });
}

fn launcher_dumps(shell: &Shell, launcher: &Launcher<Console>) {
    launcher.system().take_calls();
    shell
        .trigger_snap_shot_dumper(c"text", SnapShotDumpType::AUTO)
        .unwrap();
    let argument = "argument 100000000002071 D 0000000001 \\\"text\\\" -log 0 -dump 0\\x00";
    assert_eq!(launcher.system().take_calls()[0], argument);
}

#[test]
fn serves_versions_since_12() {
    type Server = TipcServer<1, { limits::SESSIONS }>;
    static SERVER: Server = Server::new();

    simulation::run(|| {
        ams_os::set_target_firmware(TargetFirmware::V23_0_0);
        let service = new_service(|observer| SERVER.connect(observer));
        let storage = shared(ThreadStorage::<0x8000>::new());
        let thread = storage.spawn(&ThreadOptions::new("server", 21), || SERVER.run(0));

        let object = Object::<dyn tipc::IShellInterface>::from_static(service);
        let shell = Shell::Tipc(TipcSession::new(SERVER.connect(object).unwrap()).into());
        use_service(&shell, service.launcher);

        assert_eq!(shell.process_id(ProgramId(7)), Ok(8));
        service.launcher.system().0.lock().application = Some(2);
        assert_eq!(shell.is_application_crash_report_enabled(), Ok(false));
        shell.enable_process_crash_report(2, true).unwrap();
        assert_eq!(shell.is_application_crash_report_enabled(), Ok(true));
        assert_eq!(
            shell.trigger_snap_shot_dumper(c"", SnapShotDumpType::AUTO),
            Err(sf::cmif::UNKNOWN_COMMAND_ID)
        );
        drop(shell);
        SERVER.request_stop();
        thread.unwrap().join();
    });
}
