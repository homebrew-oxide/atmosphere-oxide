// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Runs a server for GDB if the settings ask for it.

#![cfg_attr(target_os = "horizon", no_std, no_main)]

extern crate alloc;

use alloc::boxed::Box;

use ams_gdb_server::htcs::Htcs;
use ams_gdb_server::tcp::Tcp;
use ams_gdb_server::{DebugRegisters, Either, GdbServer};
use ams_mem::StaticMemory;
use ams_os::expect_success;
use ams_os::thread::system::DMNT_MAIN;
use ams_os::thread::{self, HIGHEST_PRIORITY, ThreadOptions, ThreadStorage};
use ams_pm::DebugMonitor;
use ams_runtime::{SystemModule, system_module};
use ams_settings::{SettingsItemKey, SettingsName, SystemSettings};
use ams_sm::ServiceManager;
use ams_socket::Config;

#[cfg(target_os = "horizon")]
#[global_allocator]
static HEAP: ams_mem::StaticHeap<0x4000> = ams_mem::StaticHeap::new();

#[doc(alias = "HtcsSocketCountMax")]
const HOST_SOCKET_CONFIG: ams_htcs::Config = ams_htcs::Config {
    session_count: 8,
    emulates_disconnection: true,
};

const SOCKET_CONFIG: Config = Config::SYSTEM_LIGHT;
const SOCKET_MEMORY_SIZE: usize =
    SOCKET_CONFIG.tcp_socket_memory_size() + SOCKET_CONFIG.udp_socket_memory_size();

static HOST_SOCKETS: ams_htcs::Sockets = ams_htcs::Sockets::new();
static SOCKETS: ams_socket::Sockets = ams_socket::Sockets::new();
static SOCKET_MEMORY: StaticMemory<SOCKET_MEMORY_SIZE> = StaticMemory::new();

static REGISTERS: DebugRegisters = DebugRegisters::new();
static SERVER: GdbServer<Either<ams_htcs::Socket<'static>, ams_socket::Socket<'static>>> =
    GdbServer::new(&REGISTERS);
/// The stack of the main thread, which `dmnt.gen2.json` sets, is too small for anything else.
static SERVER_THREAD: ThreadStorage<0x8000> = ThreadStorage::new();

struct DebugServer;

impl SystemModule for DebugServer {
    fn initialize() {
        #[cfg(target_os = "horizon")]
        ams_runtime::exosphere::check_api_version();
    }

    fn main() {
        thread::current().set_name(DMNT_MAIN.name);
        let options = ThreadOptions::new("dmnt.GdbServer", HIGHEST_PRIORITY - 1);
        expect_success(SERVER_THREAD.spawn(&options, serve)).join();
    }
}

fn serve() {
    let services = expect_success(ServiceManager::open());
    if let Some(transport) = open_transport(&services) {
        let monitor = &*Box::leak(Box::new(expect_success(DebugMonitor::open(&services))));
        SERVER.run(&transport, monitor);
    }
}

/// Returns nothing if the user does not want to debug.
fn open_transport(services: &ServiceManager) -> Option<Either<Htcs, Tcp>> {
    let settings = expect_success(SystemSettings::open(services));
    let is_set = |key| {
        let key = SettingsItemKey::new(key);
        let value = settings.item::<u8>(&SettingsName::new("atmosphere"), &key);
        value.is_ok_and(|value| value != 0)
    };
    if is_set("enable_htc") {
        expect_success(HOST_SOCKETS.open(services, &HOST_SOCKET_CONFIG));
        Some(Either::First(Htcs(&HOST_SOCKETS)))
    } else if is_set("enable_standalone_gdbstub") {
        let memory = SOCKET_MEMORY.take();
        expect_success(SOCKETS.open(services, &SOCKET_CONFIG, memory));
        Some(Either::Second(Tcp(&SOCKETS)))
    } else {
        None
    }
}

system_module!(DebugServer, name = "dmnt.gen2");
