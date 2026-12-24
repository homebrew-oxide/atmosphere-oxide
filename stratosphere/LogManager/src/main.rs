// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Collects the logs of all programs. The crate `ams-lm` does the work.

#![cfg_attr(target_os = "horizon", no_std, no_main)]
#![deny(unsafe_code)]
#![allow(non_snake_case, reason = "the name of the program")]

#[cfg(target_os = "horizon")]
mod horizon {
    extern crate alloc;

    use alloc::boxed::Box;

    use ams_fs_client::{initialize_for_system, set_enabled_auto_abort};
    use ams_lm::{Config, Console, LogManager, Server};
    use ams_mem::StaticHeap;
    use ams_os::expect_success;
    use ams_os::thread::system::{
        LM_FLUSH, LM_HTCS_CONNECTION, LM_IPC_SERVER, LOG_MANAGER_MAIN_THREAD,
    };
    use ams_os::thread::{self, ThreadStorage};
    use ams_runtime::exosphere::check_api_version;
    use ams_runtime::{SystemModule, system_module};
    use ams_settings::SystemSettings;
    use ams_sm::ServiceManager;
    use ams_util::KIB;

    /// The server copies each message, and the largest ones have 128 KiB.
    #[global_allocator]
    static HEAP: StaticHeap<{ 160 * KIB }> = StaticHeap::new();

    static LOGS: LogManager = LogManager::new();
    static SERVER: Server = Server::new();
    static CONSOLE: Console = Console::new();
    static SOCKETS: ams_htcs::Sockets = ams_htcs::Sockets::new();

    /// The stack of the main thread, which `LogManager.json` sets, is too small for the work.
    static MAIN_THREAD: ThreadStorage<0x8000> = ThreadStorage::new();
    const STACK_SIZE: usize = 0x4000;
    static SERVER_THREAD: ThreadStorage<STACK_SIZE> = ThreadStorage::new();
    static FLUSH_THREAD: ThreadStorage<STACK_SIZE> = ThreadStorage::new();
    static HOST_THREAD: ThreadStorage<STACK_SIZE> = ThreadStorage::new();

    fn run() {
        let services = expect_success(ServiceManager::open());
        initialize_for_system();
        set_enabled_auto_abort(false);
        let settings = expect_success(SystemSettings::open(&services));
        // Without the settings only `lm:get` has logs.
        let config = Config::read(&settings).unwrap_or_default();
        let config: &Config = Box::leak(Box::new(config));
        if config.is_host_enabled {
            let config = ams_htcs::Config {
                session_count: 2,
                emulates_disconnection: false,
            };
            expect_success(SOCKETS.open(&services, &config));
            let run = || LOGS.serve_host(&&SOCKETS);
            expect_success(HOST_THREAD.spawn(&LM_HTCS_CONNECTION.options(), run));
        }
        let run = || LOGS.flush_logs(config, &CONSOLE);
        expect_success(FLUSH_THREAD.spawn(&LM_FLUSH.options(), run));

        expect_success(LOGS.register(&SERVER, &services));
        expect_success(SERVER_THREAD.spawn(&LM_IPC_SERVER.options(), || SERVER.run()));
        expect_success(LOGS.follow_power_state(&services));
    }

    struct Logs;

    impl SystemModule for Logs {
        fn initialize() {
            check_api_version();
        }

        fn main() {
            thread::current().set_name(LOG_MANAGER_MAIN_THREAD.name);
            let options = LOG_MANAGER_MAIN_THREAD.options();
            expect_success(MAIN_THREAD.spawn(&options, run)).join();
        }
    }

    system_module!(Logs, name = "LogManager");
}

#[cfg(not(target_os = "horizon"))]
fn main() {}
