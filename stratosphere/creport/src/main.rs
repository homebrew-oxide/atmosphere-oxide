// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Saves a report when a program crashes.

#![cfg_attr(target_os = "horizon", no_std, no_main)]

use ams_creport::Arguments;
use ams_os::thread::system::CREPORT_MAIN;
use ams_os::{expect_success, thread};
use ams_runtime::{SystemModule, system_module};
use ams_sm::ServiceManager;

/// Enough for the picture, and a few pages for the file system.
#[cfg(target_os = "horizon")]
#[global_allocator]
static HEAP: ams_mem::StaticHeap<0x8_4000> = ams_mem::StaticHeap::new();

struct CrashReporter;

impl SystemModule for CrashReporter {
    fn initialize() {
        ams_fs_client::initialize_for_system();
        ams_fs_client::set_enabled_auto_abort(false);
        expect_success(ams_fs_client::mount_sd_card("sdmc"));
    }

    fn main() {
        thread::current().set_name(CREPORT_MAIN.name);
        if let Some(arguments) = Arguments::parse(arguments()) {
            ams_creport::run(&arguments, &expect_success(ServiceManager::open()));
        }
    }
}

#[cfg(target_os = "horizon")]
fn arguments() -> ams_runtime::Arguments<'static> {
    ams_runtime::arguments()
}

#[cfg(not(target_os = "horizon"))]
fn arguments() -> ams_runtime::Arguments<'static> {
    ams_runtime::Arguments::new(&[])
}

system_module!(CrashReporter, name = "creport");
