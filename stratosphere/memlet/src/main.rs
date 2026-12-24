// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

#![cfg_attr(target_os = "horizon", no_std, no_main)]
#![deny(unsafe_code)]

#[cfg(target_os = "horizon")]
mod horizon {
    use ams_mem::StaticHeap;
    use ams_memlet::{IMemletService, SERVICE_NAME};
    use ams_memlet_server::Service;
    use ams_os::expect_success;
    use ams_os::thread::system::MEMLET_MAIN;
    use ams_os::thread::{self, ThreadStorage};
    use ams_runtime::exosphere::check_api_version;
    use ams_runtime::{SystemModule, system_module};
    use ams_sf::{Object, ServerManager};
    use ams_sm::ServiceManager;

    #[doc(alias = "MemMaxSessions")]
    const SESSIONS: usize = 1;

    static SERVER: ServerManager<1, SESSIONS> = ServerManager::new();

    /// Nothing allocates, but programs need a heap.
    #[global_allocator]
    static HEAP: StaticHeap<0x10> = StaticHeap::new();

    /// The stack of the main thread, which `memlet.json` sets, is too small for the server.
    static SERVER_THREAD: ThreadStorage<0x4000> = ThreadStorage::new();

    struct AppletMemory;

    impl SystemModule for AppletMemory {
        fn initialize() {
            check_api_version();
        }

        fn main() {
            thread::current().set_name(MEMLET_MAIN.name);
            let server = SERVER_THREAD.spawn(&MEMLET_MAIN.options(), || {
                let services = expect_success(ServiceManager::open());
                let port = services.register_service(SERVICE_NAME, SESSIONS as u32, false);
                let service = Object::<dyn IMemletService>::from_static(&Service);
                SERVER.register_object(expect_success(port), service);
                SERVER.run();
            });
            expect_success(server).join();
        }
    }

    system_module!(AppletMemory, name = "memlet");
}

#[cfg(not(target_os = "horizon"))]
fn main() {}
