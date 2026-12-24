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
    use ams_os::thread::{self, ThreadStorages};
    use ams_runtime::exosphere::check_api_version;
    use ams_runtime::{SystemModule, system_module};
    use ams_settings::SystemSettings;
    use ams_sm::ServiceManager;
    use ams_util::KIB;

    /// Has the settings, open files and their paths, and the sockets.
    #[global_allocator]
    static HEAP: StaticHeap<{ 32 * KIB }> = StaticHeap::new();

    static LOGS: LogManager = LogManager::new();
    static SERVER: Server = Server::new();
    static CONSOLE: Console = Console::new();
    static SOCKETS: ams_htcs::Sockets = ams_htcs::Sockets::new();

    static THREADS: ThreadStorages<3, 0x4000> = ThreadStorages::new();

    struct Logs;

    impl SystemModule for Logs {
        fn initialize() {
            check_api_version();
        }

        fn main() {
            thread::current().set_name(LOG_MANAGER_MAIN_THREAD.name);
            let services = start();
            expect_success(LOGS.follow_power_state(&services));
        }
    }

    /// Starts the threads and registers the services.
    ///
    /// This is not inline, because its variables would stay on the stack of the main thread.
    #[inline(never)]
    fn start() -> ServiceManager {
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
            expect_success(THREADS.slot(0).spawn(&LM_HTCS_CONNECTION.options(), run));
        }
        let run = || LOGS.flush_logs(config, &CONSOLE);
        expect_success(THREADS.slot(1).spawn(&LM_FLUSH.options(), run));

        expect_success(LOGS.register(&SERVER, &services));
        let server = THREADS.slot(2);
        expect_success(server.spawn(&LM_IPC_SERVER.options(), || SERVER.run()));
        services
    }

    system_module!(Logs, name = "LogManager");
}

#[cfg(not(target_os = "horizon"))]
fn main() {}
