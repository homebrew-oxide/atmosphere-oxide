// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Keeps the error reports and the service profiles of the system. The crates `ams-erpt` and
//! `ams-sprofile` do the work.
//!
//! The reports have fields that only the owner of a private key can read. The build needs the
//! public key for them. Without it the program works, but nobody can read these fields.

#![cfg_attr(target_os = "horizon", no_std, no_main)]
#![deny(unsafe_code)]

#[cfg(target_os = "horizon")]
mod keys {
    include!(concat!(env!("OUT_DIR"), "/keys.rs"));
}

#[cfg(target_os = "horizon")]
mod horizon {
    extern crate alloc;

    use alloc::boxed::Box;

    use ams_common::TargetFirmware;
    use ams_erpt::{Config, Console, ErrorReports, PublicKey, SystemInfo, SystemStorages};
    use ams_fs_client::{initialize_for_system, set_enabled_auto_abort};
    use ams_mem::StaticHeap;
    use ams_os::thread::system::{ERPT_IPC_SERVER, ERPT_MAIN, SPROFILE_IPC_SERVER};
    use ams_os::thread::{self, ThreadStorages};
    use ams_os::{expect_success, target_firmware};
    use ams_runtime::exosphere::check_api_version;
    use ams_runtime::{SystemModule, system_module};
    use ams_settings::{Settings, SettingsItemKey, SettingsName, SystemSettings};
    use ams_sm::ServiceManager;
    use ams_sprofile::{Profiles, SystemSaveData};
    use ams_util::{KIB, TimeSpan};
    use bytemuck::Pod;

    use crate::keys::{ERPT_REPORT_EXPONENT, ERPT_REPORT_MODULUS_DEV, ERPT_REPORT_MODULUS_PROD};

    /// Has the contexts of the programs, the journal and what `sprofile` needs.
    #[global_allocator]
    #[doc(alias = "MemoryHeapSize")]
    static HEAP: StaticHeap<{ (196 + 16) * KIB }> = StaticHeap::new();

    static REPORTS: ErrorReports = ErrorReports::new();
    static REPORT_SERVER: ams_erpt::Server = ams_erpt::Server::new();
    static PROFILES: Profiles = Profiles::new(&SystemSaveData);
    static PROFILE_SERVER: ams_sprofile::Server = ams_sprofile::Server::new();

    /// One for each server.
    static THREADS: ThreadStorages<2, 0x8000> = ThreadStorages::new();

    /// Returns the value of a setting, or `default` if it is not there or has another size.
    fn setting<T: Pod>(settings: &SystemSettings, key: &'static str, default: T) -> T {
        let mut value = T::zeroed();
        let buffer = bytemuck::bytes_of_mut(&mut value);
        let name = SettingsName::new("erpt");
        match settings.read_item(&name, &SettingsItemKey::new(key), buffer) {
            Ok(size) if size == size_of::<T>() => value,
            _ => default,
        }
    }

    #[doc(alias = "IsProductionMode")]
    fn public_key(settings: &SystemSettings) -> Option<PublicKey> {
        let modulus = match setting(settings, "production_mode", 1u8) {
            0 => ERPT_REPORT_MODULUS_DEV,
            _ => ERPT_REPORT_MODULUS_PROD,
        };
        Some(PublicKey {
            modulus: modulus?,
            exponent: ERPT_REPORT_EXPONENT?,
        })
    }

    #[inline(never)]
    fn read_config(services: &ServiceManager, settings: &SystemSettings) -> Config {
        let user_settings = expect_success(Settings::open(services));
        let mut config = Config::new(expect_success(SystemInfo::read(&user_settings, settings)));
        config.serial_number = expect_success(settings.serial_number()).as_bytes().into();
        let is_cleanup_disabled = setting(settings, "disable_automatic_report_cleanup", 0u8) != 0;
        config.has_automatic_cleanup = !is_cleanup_disabled;
        if target_firmware() >= TargetFirmware::V22_0_0 {
            let seconds = setting(settings, "throttle_time_window_seconds", 3u32);
            config.throttle_time_span = TimeSpan::from_secs(seconds.into());
        }
        config.public_key = public_key(settings);
        config
    }

    /// Starts the servers.
    ///
    /// This is not inline, because its variables would stay on the stack of the main thread.
    #[inline(never)]
    fn start() -> ServiceManager {
        let services = expect_success(ServiceManager::open());
        initialize_for_system();
        set_enabled_auto_abort(false);
        let settings = expect_success(SystemSettings::open(&services));

        let console = expect_success(Console::open(&services, SystemStorages));
        let config = read_config(&services, &settings);
        expect_success(REPORTS.start(Box::new(console), &config));
        expect_success(REPORTS.register(&REPORT_SERVER, &services));
        let thread = THREADS.slot(0);
        expect_success(thread.spawn(&ERPT_IPC_SERVER.options(), || REPORT_SERVER.run()));

        if target_firmware() >= TargetFirmware::V13_0_0 {
            PROFILES.start(settings.is_debug_mode_enabled().unwrap_or(false));
            expect_success(PROFILES.register(&PROFILE_SERVER, &services));
            let thread = THREADS.slot(1);
            expect_success(thread.spawn(&SPROFILE_IPC_SERVER.options(), || PROFILE_SERVER.run()));
        }
        services
    }

    struct Erpt;

    impl SystemModule for Erpt {
        fn initialize() {
            check_api_version();
        }

        fn main() {
            thread::current().set_name(ERPT_MAIN.name);
            let services = start();
            expect_success(REPORTS.follow_power_state(&services));
        }
    }

    system_module!(Erpt, name = "erpt");
}

#[cfg(not(target_os = "horizon"))]
fn main() {}
