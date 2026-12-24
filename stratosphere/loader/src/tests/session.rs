// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The services over real sessions.

use std::sync::Arc;

use ams_fssrv_adapters::{FileSystemInterfaceAdapter, FileSystemObjectPools};
use ams_fssrv_sf::IFileSystem;
use ams_fssystem_fs::external_code;
use ams_ldr::{
    DebugMonitor, IDebugMonitorInterface, IShellInterface, ModuleInfo, ProcessManager, Shell,
};
use ams_ncm_types::SystemAppletId;
use ams_os::thread::{ThreadOptions, ThreadStorage};
use ams_results::ldr;
use ams_sf::{Object, ServerManager, Session};
use ams_svc_user::{Handle, process_id};

use super::files::byte;
use super::*;
use crate::limits;

type Server = ServerManager<0, { limits::SESSIONS + 1 }, { limits::POINTER_BUFFER_SIZE }>;

fn shared<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

struct Clients {
    loader: &'static Loader<Console>,
    process_manager: ProcessManager,
    shell: Shell,
    debug_monitor: DebugMonitor,
}

/// Runs a server while a test runs, which must close all sessions.
fn with_server(test: impl FnOnce(&'static Server)) {
    let server: &'static Server = shared(ServerManager::new());
    let storage = shared(ThreadStorage::<0x8000>::new());
    let thread = storage.spawn(&ThreadOptions::new("server", 16), || server.run());
    test(server);
    server.request_stop();
    thread.unwrap().join();
}

/// Runs a test with one client for each service.
fn with_clients(firmware: TargetFirmware, test: impl FnOnce(&Clients)) {
    run(|| {
        set_target_firmware(firmware);
        let loader: &'static Loader<Console> = Box::leak(new_loader());
        with_server(|server| {
            let session = |session: Result<_>| Session::new(session.unwrap()).unwrap();
            let process_manager = Object::<dyn IProcessManagerInterface>::from_static(loader);
            let shell = Object::<dyn IShellInterface>::from_static(loader);
            let debug_monitor = Object::<dyn IDebugMonitorInterface>::from_static(loader);
            test(&Clients {
                loader,
                process_manager: ProcessManager::from_session(session(
                    server.connect(process_manager),
                )),
                shell: Shell::from_session(session(server.connect(shell))),
                debug_monitor: DebugMonitor::from_session(session(server.connect(debug_monitor))),
            });
        });
        set_target_firmware(TargetFirmware::CURRENT);
    });
}

impl Clients {
    /// Starts a program and returns the ID of its process.
    fn start(&self, location: ProgramLocation) -> Result<u64> {
        let manager = &self.process_manager;
        let attributes = ProgramAttributes::default();
        let (info, status) = manager.program_info_with_override(location, attributes)?;
        assert_eq!(info.program_id, location.program_id);
        let pin = manager.pin_program_with_override(location, status)?;
        let flags = CreateProcessFlags::empty();
        let process = manager.create_process(pin, flags, Handle::INVALID, attributes);
        let id = process.map(|process| process_id(process.raw()).unwrap());
        id.inspect_err(|_| manager.unpin_program(pin).unwrap())
    }
}

#[test]
fn the_process_manager_starts_programs() {
    with_clients(TargetFirmware::V9_2_0, |clients| {
        install_system(clients.loader);
        let status = OverrideStatus {
            keys_held: 3,
            ..OverrideStatus::default()
        };
        let console = clients.loader.system();
        console.settings.lock().overrides.insert(SYSTEM_ID, status);
        let manager = &clients.process_manager;
        let attributes = ProgramAttributes::default();
        let (info, found) = manager
            .program_info_with_override(SYSTEM, attributes)
            .unwrap();
        assert_eq!((info.program_id, found), (SYSTEM_ID, status));
        assert_eq!(manager.program_info(SYSTEM, attributes), Ok(info));

        let id = clients.start(SYSTEM).unwrap();
        let process = console.process(id);
        assert_eq!(process.memory[0], byte(1, 0, 0));
        let mut modules = [ModuleInfo::default(); 3];
        let count = clients.debug_monitor.process_modules(&mut modules, id);
        assert_eq!(count, Ok(1));
        assert_eq!(modules[0].module_id[..2], [1, 0]);
        assert_eq!(modules[0].address, process.parameter.code_address);
        assert_eq!(modules[0].size, 0x6000);
        assert_eq!(clients.debug_monitor.process_modules(&mut [], id), Ok(0));
        let result = clients.debug_monitor.process_modules(&mut modules, 5);
        assert_eq!(result, Err(ldr::NOT_PINNED));

        let pin = manager.pin_program(SYSTEM).unwrap();
        manager.unpin_program(pin).unwrap();
        assert_eq!(manager.unpin_program(pin), Err(ldr::NOT_PINNED));
    });
}

#[test]
fn the_loader_knows_what_started_before_the_home_menu() {
    with_clients(TargetFirmware::V9_2_0, |clients| {
        let home_menu = ProgramId::from(SystemAppletId::QLAUNCH);
        let ids = [SYSTEM_ID, home_menu, ProgramId(0x0100_0000_0000_1001)];
        for (index, id) in ids.into_iter().enumerate() {
            let content = small_program(NpdmFile::new(id).build());
            let location = ProgramLocation::new(id, StorageId::BUILT_IN_SYSTEM);
            clients.loader.system().install(location, &content);
            let manager = &clients.process_manager;
            assert_eq!(manager.has_launched_boot_program(id), Ok(false));
            clients.start(location).unwrap();
            let is_known = index < 2;
            assert_eq!(manager.has_launched_boot_program(id), Ok(is_known));
            let monitor = &clients.debug_monitor;
            assert_eq!(monitor.has_launched_boot_program(id), Ok(is_known));
            assert_eq!(clients.loader.has_launched(id), is_known);
        }
    });
}

#[test]
fn arguments_stay_until_they_are_flushed() {
    // The command has another form since 11.0.0.
    for firmware in [TargetFirmware::V9_2_0, TargetFirmware::CURRENT] {
        with_clients(firmware, |clients| {
            let (shell, monitor) = (&clients.shell, &clients.debug_monitor);
            let program = |index: u64| ProgramId(0x100 + index);
            shell.set_program_argument(SYSTEM_ID, b"first").unwrap();
            monitor.set_program_argument(SYSTEM_ID, b"second").unwrap();
            for index in 1..10 {
                shell.set_program_argument(program(index), b"").unwrap();
            }
            let result = shell.set_program_argument(program(10), b"");
            assert_eq!(result, Err(ldr::ARGUMENT_COUNT_OVERFLOW));

            set_target_firmware(TargetFirmware::V9_2_0);
            install_system(clients.loader);
            for _ in 0..2 {
                let id = clients.start(SYSTEM).unwrap();
                let process = clients.loader.system().process(id);
                assert_eq!(process.memory[0x6000 + 4..][..4], [6, 0, 0, 0]);
                assert_eq!(process.memory[0x6000 + 0x20..][..7], *b"second\0");
            }
            set_target_firmware(firmware);
            monitor.flush_arguments().unwrap();
            shell.set_program_argument(program(10), b"").unwrap();
            shell.flush_arguments().unwrap();
            set_target_firmware(TargetFirmware::V9_2_0);
            let id = clients.start(SYSTEM).unwrap();
            assert_eq!(clients.loader.system().process(id).memory.len(), 0x6000);
        });
    }
}

#[test]
fn arguments_have_a_largest_size() {
    with_old_loader(|loader| {
        assert_eq!(loader.set_arguments(SYSTEM_ID, &[1; 0x7FFF]), Ok(()));
        let result = loader.set_arguments(SYSTEM_ID, &[1; 0x8000]);
        assert_eq!(result, Err(ldr::ARGUMENT_OVERFLOW));
    });
}

#[test]
fn another_process_provides_the_files_of_a_program() {
    with_clients(TargetFirmware::V9_2_0, |clients| {
        install_system(clients.loader);
        let main_of = || {
            let id = clients.start(SYSTEM)?;
            Ok(clients.loader.system().process(id).memory[0])
        };
        // The thread of the loader waits for this server.
        with_server(|server| {
            let register = |main| {
                let session = clients.shell.register_external_code(SYSTEM_ID).unwrap();
                let files = small_program(NpdmFile::new(SYSTEM_ID).build()).files;
                files.add("/main", main);
                let pools = shared(FileSystemObjectPools::<3, 1>::new());
                let adapter = shared(FileSystemInterfaceAdapter::new(Arc::new(files), pools));
                let object = Object::<dyn IFileSystem>::from_static(adapter);
                server.add_session(session, object).unwrap();
            };
            register(NsoFile::new(7, [0x100; 3], 0, Compression::None).build());
            assert_eq!(main_of(), Ok(byte(7, 0, 0)));
            // It is only for one start.
            assert_eq!(main_of(), Ok(byte(1, 0, 0)));

            register(b"nothing".to_vec());
            assert_eq!(main_of(), Err(ldr::INVALID_NSO));
            clients.shell.unregister_external_code(SYSTEM_ID).unwrap();
        });
        assert_eq!(main_of(), Ok(byte(1, 0, 0)));
        assert!(external_code::file_system(SYSTEM_ID).unwrap().is_none());
    });
}
