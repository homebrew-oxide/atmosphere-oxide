// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Runs a server for GDB if a setting asks for it.

#![cfg_attr(target_os = "horizon", no_std, no_main)]

extern crate alloc;

use alloc::boxed::Box;

use ams_gdb_server::tcp::Tcp;
use ams_gdb_server::{DebugRegisters, GdbServer};
use ams_mem::StaticMemory;
use ams_os::expect_success;
use ams_os::thread::{HIGHEST_PRIORITY, ThreadOptions, ThreadStorage};
use ams_pm::DebugMonitor;
use ams_runtime::{SystemModule, system_module};
use ams_settings::{SettingsItemKey, SettingsName, SystemSettings};
use ams_sm::ServiceManager;
use ams_socket::{Config, Socket, Sockets};

#[cfg(target_os = "horizon")]
#[global_allocator]
static HEAP: ams_mem::StaticHeap<0x4000> = ams_mem::StaticHeap::new();

const SOCKET_CONFIG: Config = Config::SYSTEM_LIGHT;
const SOCKET_MEMORY_SIZE: usize =
    SOCKET_CONFIG.tcp_socket_memory_size() + SOCKET_CONFIG.udp_socket_memory_size();

static SOCKETS: Sockets = Sockets::new();
static SOCKET_MEMORY: StaticMemory<SOCKET_MEMORY_SIZE> = StaticMemory::new();

static REGISTERS: DebugRegisters = DebugRegisters::new();
static SERVER: GdbServer<Socket<'static>> = GdbServer::new(&REGISTERS);
static SERVER_THREAD: ThreadStorage<0x8000> = ThreadStorage::new();

struct DebugServer;

impl SystemModule for DebugServer {
    fn initialize() {
        #[cfg(target_os = "horizon")]
        ams_runtime::exosphere::check_api_version();
    }

    fn main() {
        let services = expect_success(ServiceManager::open());
        if !is_enabled(&services) {
            return;
        }
        let monitor = &*Box::leak(Box::new(expect_success(DebugMonitor::open(&services))));
        let memory = SOCKET_MEMORY.take();
        expect_success(SOCKETS.open(&services, &SOCKET_CONFIG, memory));

        let options = ThreadOptions::new("dmnt.GdbServer", HIGHEST_PRIORITY - 1);
        let serve = move || SERVER.run(&Tcp(&SOCKETS), monitor);
        expect_success(SERVER_THREAD.spawn(&options, serve)).join();
    }
}

#[doc(alias = "IsStandaloneGdbstubEnabled")]
fn is_enabled(services: &ServiceManager) -> bool {
    let settings = expect_success(SystemSettings::open(services));
    let key = SettingsItemKey::new("enable_standalone_gdbstub");
    let value = settings.item::<u8>(&SettingsName::new("atmosphere"), &key);
    value.is_ok_and(|value| value != 0)
}

system_module!(DebugServer, name = "dmnt.gen2");
