// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The services over real sessions, with the clients of `ams-pm`.

use std::boxed::Box;

use ams_ldr::ProgramInfoFlags;
use ams_ncm_types::ProgramId;
use ams_os::thread::{ThreadOptions, ThreadStorage};
use ams_pm::{
    BootMode, BootModeInterfaceClient, BootModes, DebugMonitor, DebugMonitorInterfaceClient,
    DeprecatedDebugMonitorInterfaceClient, DeprecatedShellInterfaceClient, IBootModeInterface,
    IDebugMonitorInterface, IDeprecatedDebugMonitorInterface, IDeprecatedShellInterface,
    IInformationInterface, IShellInterface, Information, LaunchFlags, ProcessEvent,
    ResourceLimitGroup, Shell, ShellInterfaceClient,
};
use ams_results::{pm, sf};
use ams_sf::{Object, ServerManager, Session, TargetFirmware};
use ams_svc::{LimitableResource, ProcessState};
use ams_svc_user::OwnedHandle;

use super::console::{Console, Manager, OVERRIDE_STATUS, with_console};
use crate::{BootModeService, Service};

type Server = ServerManager<1, 8>;

fn session(handle: OwnedHandle) -> Session {
    Session::new(handle).unwrap()
}

/// Runs a test with a server for the services of a process manager.
fn with_services(
    firmware: TargetFirmware,
    test: impl Fn(&Console, &'static Service<Console, Console>, &'static Server),
) {
    with_console(firmware, |console, manager: &'static Manager| {
        let server: &'static Server = Box::leak(Box::new(ServerManager::new()));
        let storage: &ThreadStorage<0x8000> = Box::leak(Box::new(ThreadStorage::new()));
        let options = ThreadOptions::new("server", 21);
        let thread = storage.spawn(&options, || server.run()).unwrap();
        test(console, Box::leak(Box::new(Service(manager))), server);
        server.request_stop();
        thread.join();
    });
}

#[test]
fn serves_current_systems() {
    with_services(TargetFirmware::V8_0_0, |console, service, server| {
        let connect_shell = || {
            let object = Object::<dyn IShellInterface>::from_static(service);
            session(server.connect(object).unwrap())
        };
        let shell = Shell::from_session(connect_shell());
        let object = Object::<dyn IDebugMonitorInterface>::from_static(service);
        let debug_session = session(server.connect(object).unwrap());
        let more_debug_commands =
            DebugMonitorInterfaceClient::from(debug_session.try_clone().unwrap());
        let debug_monitor = DebugMonitor::from_session(debug_session);
        let object = Object::<dyn IInformationInterface>::from_static(service);
        let information = Information::from_session(session(server.connect(object).unwrap()));

        let event = shell.process_event().unwrap();
        let program_id = ProgramId(0x10);
        let location = console.add_program(program_id.0, ProgramInfoFlags::APPLICATION);
        let hook = debug_monitor.hook_to_create_application_process().unwrap();
        let flags = LaunchFlags::SIGNAL_ON_EXIT;
        assert_eq!(shell.launch_program(location, flags), Ok(0x80));
        assert!(hook.try_wait());
        assert_eq!(
            shell.launch_program(location, flags),
            Err(pm::APPLICATION_RUNNING)
        );
        debug_monitor.start_process(0x80).unwrap();

        assert_eq!(shell.application_process_id(), Ok(0x80));
        assert_eq!(debug_monitor.application_process_id(), Ok(0x80));
        assert_eq!(shell.process_id(program_id), Ok(0x80));
        assert_eq!(debug_monitor.process_id(program_id), Ok(0x80));
        assert_eq!(information.process_id(program_id), Ok(0x80));
        assert_eq!(debug_monitor.program_id(0x80), Ok(program_id));
        assert_eq!(information.program_id(0x80), Ok(program_id));
        assert_eq!(information.program_id(0x81), Err(pm::PROCESS_NOT_FOUND));
        assert_eq!(information.has_launched_boot_program(program_id), Ok(true));
        let info = information.process_info(0x80);
        assert_eq!(info, Ok((location, OVERRIDE_STATUS)));
        let details = debug_monitor.process_info(0x80).unwrap();
        assert_eq!(details.location, location);
        assert_eq!(details.override_status, OVERRIDE_STATUS);
        assert!(details.handle.is_some());

        console.change(0x80, ProcessState::CRASHED);
        assert!(event.try_wait());
        let info = shell.process_event_info().unwrap();
        assert_eq!(info.process_event(), Some(ProcessEvent::EXCEPTION));
        let mut ids = [0; 2];
        let count = more_debug_commands.get_exception_process_id_list(&mut ids);
        assert_eq!((count, ids), (Ok(1), [0x80, 0]));

        shell.terminate_process(0x80).unwrap();
        event.wait();
        let info = shell.process_event_info().unwrap();
        assert_eq!(info.process_event(), Some(ProcessEvent::EXITED));
        assert_eq!(info.process_id, 0x80);

        debug_monitor.hook_to_create_process(program_id).unwrap();
        more_debug_commands.clear_hook(1).unwrap();
        debug_monitor.hook_to_create_process(program_id).unwrap();

        shell.boost_system_memory_resource_limit(0x1000).unwrap();
        shell.boost_application_thread_resource_limit().unwrap();
        shell.boost_system_thread_resource_limit().unwrap();
        console.set_usage(&[5], &[]);
        let limit = debug_monitor.current_limit_info(
            ResourceLimitGroup::APPLET,
            LimitableResource::THREAD_COUNT_MAX,
        );
        assert_eq!(limit, Ok((5, 256)));
        console.set_usage(&[1, 2, 3, 4, 5], &[]);
        let value = information.applet_resource_limit_current_value().unwrap();
        assert_eq!((value.physical_memory, value.session_count), (1, 5));
        let value = information.applet_resource_limit_peak_value().unwrap();
        assert_eq!(value.thread_count, 0x21);

        console.set_boot_mode(false, true);
        let commands = ShellInterfaceClient::from(connect_shell());
        assert!(commands.get_boot_finished_event_handle().unwrap().is_some());
        assert_eq!(
            commands.terminate_program(program_id),
            Err(pm::PROCESS_NOT_FOUND)
        );
    });
}

#[test]
fn serves_old_systems() {
    with_services(TargetFirmware::V4_1_0, |console, service, server| {
        let object = Object::<dyn IDeprecatedShellInterface>::from_static(service);
        let shell = DeprecatedShellInterfaceClient::from(session(server.connect(object).unwrap()));
        let object = Object::<dyn IDeprecatedDebugMonitorInterface>::from_static(service);
        let debug_monitor =
            DeprecatedDebugMonitorInterfaceClient::from(session(server.connect(object).unwrap()));

        let location = console.add_program(0x10, ProgramInfoFlags::SYSTEM_MODULE);
        let flags = LaunchFlags::SIGNAL_ON_EXIT | LaunchFlags::START_SUSPENDED;
        assert_eq!(shell.launch_program(location, flags.value()), Ok(0x80));
        debug_monitor.start_process(0x80).unwrap();
        assert_eq!(debug_monitor.get_module_id_list(&mut [0; 0x40], 0), Ok(0));

        console.change(0x80, ProcessState::CRASHED);
        shell.clear_exception_occurred(0x80).unwrap();
        assert_eq!(shell.cleanup_process(0x80), Err(pm::NOT_TERMINATED));
        console.change(0x80, ProcessState::TERMINATED);
        let info = shell.get_process_event_info().unwrap();
        // The numbers of events were different.
        assert_eq!((info.event, info.process_id), (2, 0x80));
        shell.cleanup_process(0x80).unwrap();
        assert_eq!(shell.get_process_event_info().unwrap().event, 0);
    });
    with_services(TargetFirmware::V3_0_0, |_, service, server| {
        let object = Object::<dyn IDeprecatedShellInterface>::from_static(service);
        let shell = DeprecatedShellInterfaceClient::from(session(server.connect(object).unwrap()));
        assert_eq!(
            shell.boost_system_memory_resource_limit(0),
            Err(sf::cmif::UNKNOWN_COMMAND_ID)
        );
    });
}

#[test]
fn remembers_the_boot_mode() {
    with_services(TargetFirmware::V8_0_0, |_, _, server| {
        let service: &'static BootModeService = Box::leak(Box::default());
        let connect = || {
            let object = Object::<dyn IBootModeInterface>::from_static(service);
            session(server.connect(object).unwrap())
        };
        let modes = BootModes::from_session(connect());
        assert_eq!(modes.boot_mode(), Ok(BootMode::NORMAL));
        modes.set_maintenance_boot().unwrap();
        assert_eq!(modes.boot_mode(), Ok(BootMode::MAINTENANCE));

        let commands = BootModeInterfaceClient::from(connect());
        commands.set_unknown(3).unwrap();
        assert_eq!(commands.set_unknown(4), Err(pm::UNKNOWN7));
        assert_eq!(commands.get_unknown(), Ok(3));
    });
}
