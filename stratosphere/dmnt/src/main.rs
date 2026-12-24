// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Runs cheats on applications, and serves them to other programs.

#![cfg_attr(target_os = "horizon", no_std, no_main)]

extern crate alloc;

use alloc::boxed::Box;

use ams_cheat::{CheatManager, CheatMemory, Options};
use ams_dmnt::{ICheatInterface, SERVICE_NAME};
use ams_hid::Controllers;
use ams_os::expect_success;
use ams_os::thread::system::{DMNT_IPC, DMNT_MAIN};
use ams_os::thread::{self, ThreadStorage};
use ams_runtime::{SystemModule, system_module};
use ams_settings::{SettingsItemKey, SettingsName, SystemSettings};
use ams_sf::{Object, ServerManager};
use ams_sm::ServiceManager;

/// Has open files, their paths and a few objects that stay.
#[cfg(target_os = "horizon")]
#[global_allocator]
static HEAP: ams_mem::StaticHeap<0x4000> = ams_mem::StaticHeap::new();

#[doc(alias = "CheatMaxSessions")]
const SESSIONS: usize = 2;

/// Serves one session, and the main thread serves the other one.
static SERVER_THREAD: ThreadStorage<0x5000> = ThreadStorage::new();
static SERVER: ServerManager<1, SESSIONS> = ServerManager::new();

static CONTROLLERS: Controllers = Controllers::new();
static CHEAT_MEMORY: CheatMemory = CheatMemory::new();

struct DebugMonitor;

impl SystemModule for DebugMonitor {
    fn initialize() {
        ams_fs_client::initialize_for_system();
        ams_fs_client::set_enabled_auto_abort(false);
        expect_success(ams_fs_client::mount_sd_card("sdmc"));
        #[cfg(target_os = "horizon")]
        ams_runtime::exosphere::check_api_version();
    }

    fn main() {
        thread::current().set_name(DMNT_MAIN.name);
        start();
        expect_success(SERVER_THREAD.spawn(&DMNT_IPC.options(), || SERVER.run()));
        SERVER.run();
    }
}

/// Starts the cheats and registers the service.
///
/// This is not inline, because its variables would stay on the stack of the main thread.
#[inline(never)]
fn start() {
    let services = &*Box::leak(Box::new(expect_success(ServiceManager::open())));
    let manager = CheatManager::new(
        &CHEAT_MEMORY,
        expect_success(ams_pm::DebugMonitor::open(services)),
        expect_success(ams_ldr::DebugMonitor::open(services)),
        // Applications start long after `hid`, so there is no need to ask for it.
        Box::new(|| CONTROLLERS.keys_held(services, || true)),
        options(services),
    );
    let manager = &*Box::leak(Box::new(expect_success(manager)));
    manager.start();

    let port = services.register_service(SERVICE_NAME, SESSIONS as u32, false);
    let service = Object::<dyn ICheatInterface>::from_static(manager);
    SERVER.register_object(expect_success(port), service);
}

/// Settings that the user does not have keep their defaults.
fn options(services: &ServiceManager) -> Options {
    let settings = expect_success(SystemSettings::open(services));
    let is_set = |key, default| {
        let key = SettingsItemKey::new(key);
        let value = settings.item::<u8>(&SettingsName::new("atmosphere"), &key);
        value.map_or(default, |value| value != 0)
    };
    let default = Options::default();
    Options {
        enables_cheats: is_set("dmnt_cheats_enabled_by_default", default.enables_cheats),
        always_saves_toggles: is_set(
            "dmnt_always_save_cheat_toggles",
            default.always_saves_toggles,
        ),
    }
}

system_module!(DebugMonitor, name = "dmnt");
