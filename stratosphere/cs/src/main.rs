// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Answers commands of a development computer. The crates `ams-scs` and `ams-cs` do the work.

#![cfg_attr(target_os = "horizon", no_std, no_main)]
#![deny(unsafe_code)]

#[cfg(target_os = "horizon")]
mod horizon {
    extern crate alloc;

    use alloc::boxed::Box;

    use ams_cs::{Commands, Console, start_target_io_server};
    use ams_htc_tenv::{IServiceManager, SERVICE_NAME, Service};
    use ams_mem::StaticHeap;
    use ams_os::expect_success;
    use ams_os::thread::system::{CS_MAIN, SCS_SHELL_EVENT_HANDLER, SCS_SHELL_SERVER};
    use ams_os::thread::{self, ThreadStorage};
    use ams_runtime::exosphere::check_api_version;
    use ams_runtime::{SystemModule, system_module};
    use ams_scs::{Server, Shell, ShellServer, TARGET_ENVIRONMENT_SESSIONS};
    use ams_settings::SystemSettings;
    use ams_sf::{Object, ObjectPool};
    use ams_sm::ServiceManager;
    use ams_util::KIB;

    #[global_allocator]
    static HEAP: StaticHeap<{ 32 * KIB }> = StaticHeap::new();

    static SOCKETS: ams_htcs::Sockets = ams_htcs::Sockets::new();
    #[doc(alias = "HtcsSocketCountMax")]
    const SOCKET_SESSIONS: usize = 6;

    static SHELL: Shell = Shell::new();
    static SHELL_SERVERS: [ShellServer; 2] = [
        ShellServer::new("iywys@$cs"),
        ShellServer::new("iywys@$csForRunnerTools"),
    ];

    type TargetEnvironment = ams_htc_tenv::ServiceManager<TARGET_ENVIRONMENT_SESSIONS>;
    static ENVIRONMENTS: ObjectPool<Service, TARGET_ENVIRONMENT_SESSIONS> = ObjectPool::new();
    static TARGET_ENVIRONMENT: TargetEnvironment = TargetEnvironment::new(&ENVIRONMENTS);
    static SERVER: Server = Server::new();

    const STACK_SIZE: usize = 0x4000;
    static SHELL_THREADS: [ThreadStorage<STACK_SIZE>; SHELL_SERVERS.len()] =
        [const { ThreadStorage::new() }; _];
    static EVENT_THREAD: ThreadStorage<STACK_SIZE> = ThreadStorage::new();

    struct Cs;

    impl SystemModule for Cs {
        fn initialize() {
            check_api_version();
        }

        fn main() {
            thread::current().set_name(CS_MAIN.name);
            let services = expect_success(ServiceManager::open());
            let loader = expect_success(ams_ldr::Shell::open(&services));
            let launcher = expect_success(ams_pgl::Shell::open(&services));
            let settings = expect_success(SystemSettings::open(&services));
            let config = ams_htcs::Config {
                session_count: SOCKET_SESSIONS,
                emulates_disconnection: true,
            };
            expect_success(SOCKETS.open(&services, &config));

            // The commands work without it.
            let _ = start_target_io_server(&loader, &launcher);

            let observer = expect_success(launcher.create_shell_event());
            let follow = move || expect_success(SHELL.follow_processes(&observer));
            expect_success(EVENT_THREAD.spawn(&SCS_SHELL_EVENT_HANDLER.options(), follow));

            let port =
                services.register_service(SERVICE_NAME, TARGET_ENVIRONMENT_SESSIONS as u32, false);
            let object = Object::<dyn IServiceManager>::from_static(&TARGET_ENVIRONMENT);
            SERVER.register_object(expect_success(port), object);

            let console = Console { services, settings };
            let commands: &Commands<Console> = Box::leak(Box::new(Commands(console)));
            for (server, thread) in SHELL_SERVERS.iter().zip(&SHELL_THREADS) {
                let run = || server.run(&&SOCKETS, &SHELL, commands);
                expect_success(thread.spawn(&SCS_SHELL_SERVER.options(), run));
            }
            SERVER.run();
        }
    }

    system_module!(Cs, name = "cs");
}

#[cfg(not(target_os = "horizon"))]
fn main() {}
