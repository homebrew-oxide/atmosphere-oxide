// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

extern crate alloc;

mod kernel;
mod services;

use alloc::boxed::Box;

use ams_mem::StaticHeap;
use ams_os::thread::system::{PM_MAIN, PM_PROCESS_TRACK};
use ams_os::thread::{self, ThreadStorage};
use ams_os::{expect_success, target_firmware};
use ams_pm::{
    IBootModeInterface, IDebugMonitorInterface, IDeprecatedDebugMonitorInterface,
    IDeprecatedShellInterface, IInformationInterface, IShellInterface,
};
use ams_pm_server::{
    BootModeService, ProcessManager, Service, limits, register_privileged_processes,
};
use ams_runtime::exosphere::check_api_version;
use ams_runtime::{SystemModule, system_module, update_target_firmware};
use ams_sf::{Object, ServerManager, TargetFirmware};
use ams_sm::{ServiceManager, ServiceName};

use kernel::Console;
use services::{Registries, System};

type Manager = ProcessManager<Console, System>;

const PORTS: usize = 4;

static SERVER: ServerManager<PORTS, { limits::SESSIONS }> = ServerManager::new();
static BOOT_MODE: BootModeService = BootModeService::new();

/// Has the list of processes and the session with the file system server.
#[global_allocator]
static HEAP: StaticHeap<0x8000> = StaticHeap::new();

/// The stack of the main thread, which `pm.json` sets, is too small for the server.
static SERVER_THREAD: ThreadStorage<0x6000> = ThreadStorage::new();
static TRACKER_THREAD: ThreadStorage<0x4000> = ThreadStorage::new();

/// Lets the other programs of the kernel go on, and connects to them.
#[doc(alias = "InitializeSystemModule")]
fn connect() -> System {
    let services = expect_success(ServiceManager::open());
    let registries = Registries::open(&services);
    register_privileged_processes(&Console, &registries);

    // The first call also tells the service manager to look for the version of the system, and the
    // second one that it is certain.
    expect_success(registries.manager.end_initial_defers());
    update_target_firmware();
    expect_success(registries.manager.end_initial_defers());

    let system = System::open(services, registries);
    check_api_version();
    system
}

fn register_services(manager: &'static Manager) {
    let service: &'static Service<Console, System> = Box::leak(Box::new(Service(manager)));
    let services = expect_success(ServiceManager::open());
    let port = |name, sessions: usize| {
        let name = ServiceName::new(name);
        expect_success(services.register_service(name, sessions as u32, false))
    };

    let shell = port("pm:shell", limits::SHELL);
    let debug_monitor = port("pm:dmnt", limits::DEBUG_MONITOR);
    if target_firmware() >= TargetFirmware::V5_0_0 {
        SERVER.register_object(shell, Object::<dyn IShellInterface>::from_static(service));
        SERVER.register_object(
            debug_monitor,
            Object::<dyn IDebugMonitorInterface>::from_static(service),
        );
    } else {
        SERVER.register_object(
            shell,
            Object::<dyn IDeprecatedShellInterface>::from_static(service),
        );
        SERVER.register_object(
            debug_monitor,
            Object::<dyn IDeprecatedDebugMonitorInterface>::from_static(service),
        );
    }
    SERVER.register_object(
        port("pm:bm", limits::BOOT_MODE),
        Object::<dyn IBootModeInterface>::from_static(&BOOT_MODE),
    );
    SERVER.register_object(
        port("pm:info", limits::INFORMATION),
        Object::<dyn IInformationInterface>::from_static(service),
    );
}

fn run() {
    let manager: &'static Manager = Box::leak(Box::new(ProcessManager::new(Console, connect())));
    let tracker = TRACKER_THREAD.spawn(&PM_PROCESS_TRACK.options(), || manager.run_tracker());
    expect_success(tracker);
    register_services(manager);
    SERVER.run();
}

struct ProcessManagerProgram;

impl SystemModule for ProcessManagerProgram {
    fn main() {
        thread::current().set_name(PM_MAIN.name);
        expect_success(SERVER_THREAD.spawn(&PM_MAIN.options(), run)).join();
    }
}

system_module!(ProcessManagerProgram, name = "pm");
