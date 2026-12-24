// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The services `fsp-srv`, `fsp-pr` and `fsp-ldr`.
//!
//! A program calls [`register_services`], and then `run` of the [`MANAGER`] on
//! [`ACTIVE_SESSION_COUNT`] threads.

use ams_fssrv_sf::{
    FILE_SYSTEM_PROXY_FOR_LOADER_SERVICE_NAME, FILE_SYSTEM_PROXY_SERVICE_NAME, IFileSystemProxy,
    IFileSystemProxyForLoader, IProgramRegistry, PROGRAM_REGISTRY_SERVICE_NAME,
};
use ams_os::Mutex;
use ams_results::Result;
use ams_sf::{AnyObject, Cmif, Object, ServerManager};
use ams_sm::ServiceManager;
use ams_svc_user::OwnedHandle;

use crate::program_registry::{InvalidProgramRegistryService, ProgramRegistryService};
use crate::proxy::{FileSystemProxy, InvalidFileSystemProxyForLoader};

/// Which clients a thread serves first.
#[doc(alias = "FileSystemProxyServerSessionType")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum SessionType {
    Any = 0,
    Realtime = 1,
    Background = 2,
    Other = 3,
}

/// How many threads serve clients at the same time.
#[doc(alias = "FileSystemProxyServerActiveSessionCount")]
pub const ACTIVE_SESSION_COUNT: usize = 5;

const FILE_SYSTEM_PROXY_SESSIONS: u32 = 59;
const PROGRAM_REGISTRY_SESSIONS: u32 = 1;
const FILE_SYSTEM_PROXY_FOR_LOADER_SESSIONS: u32 = 1;
const SESSIONS: usize = (FILE_SYSTEM_PROXY_SESSIONS
    + PROGRAM_REGISTRY_SESSIONS
    + FILE_SYSTEM_PROXY_FOR_LOADER_SESSIONS) as usize;

/// Serves the clients of all three services.
#[doc(alias = "FileSystemProxyServerManager")]
pub static MANAGER: ServerManager<3, SESSIONS, 0x800, 0x40, 0x4000> = ServerManager::new();

/// What the first client of `fsp-pr` gets.
static PROGRAM_REGISTRY: Mutex<Option<&'static ProgramRegistryService>> = Mutex::new(None);
/// What the first client of `fsp-ldr` gets.
static PROXY_FOR_LOADER: Mutex<Option<&'static FileSystemProxy>> = Mutex::new(None);

/// Registers the services at the service manager.
#[doc(alias = "InitializeFileSystemProxyServer")]
pub fn register_services(
    service_manager: &ServiceManager,
    proxy: &'static FileSystemProxy,
    program_registry: &'static ProgramRegistryService,
) -> Result {
    let register = |name, max_sessions| service_manager.register_service(name, max_sessions, false);
    let ports = [
        register(FILE_SYSTEM_PROXY_SERVICE_NAME, FILE_SYSTEM_PROXY_SESSIONS)?,
        register(PROGRAM_REGISTRY_SERVICE_NAME, PROGRAM_REGISTRY_SESSIONS)?,
        register(
            FILE_SYSTEM_PROXY_FOR_LOADER_SERVICE_NAME,
            FILE_SYSTEM_PROXY_FOR_LOADER_SESSIONS,
        )?,
    ];
    register_ports(ports, proxy, program_registry);
    Ok(())
}

/// Serves clients of `ports`, which are for `fsp-srv`, `fsp-pr` and `fsp-ldr`.
///
/// Only the first client of each of the last two can do something. For all others, every command
/// fails with [`PORT_ACCEPTABLE_COUNT_LIMITED`](ams_results::fs::PORT_ACCEPTABLE_COUNT_LIMITED).
pub fn register_ports(
    ports: [OwnedHandle; 3],
    proxy: &'static FileSystemProxy,
    program_registry: &'static ProgramRegistryService,
) {
    *PROGRAM_REGISTRY.lock() = Some(program_registry);
    *PROXY_FOR_LOADER.lock() = Some(proxy);

    let [proxy_port, program_registry_port, loader_port] = ports;
    MANAGER.register_object(
        proxy_port,
        Object::<dyn IFileSystemProxy>::from_static(proxy),
    );
    MANAGER.register_factory(program_registry_port, accept_program_registry);
    MANAGER.register_factory(loader_port, accept_loader);
}

fn accept_program_registry() -> Result<AnyObject<Cmif>> {
    let service: &'static dyn IProgramRegistry = match PROGRAM_REGISTRY.lock().take() {
        Some(service) => service,
        None => &InvalidProgramRegistryService,
    };
    Ok(Object::from_static(service).into())
}

fn accept_loader() -> Result<AnyObject<Cmif>> {
    let service: &'static dyn IFileSystemProxyForLoader = match PROXY_FOR_LOADER.lock().take() {
        Some(proxy) => proxy,
        None => &InvalidFileSystemProxyForLoader,
    };
    Ok(Object::from_static(service).into())
}
