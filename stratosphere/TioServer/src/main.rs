// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

#![cfg_attr(target_os = "horizon", no_std, no_main)]
#![deny(unsafe_code)]
#![allow(non_snake_case, reason = "the name of the program")]

#[cfg(target_os = "horizon")]
mod horizon {
    use ams_fs::EventNotifier;
    use ams_fs_client::{
        initialize_for_system, is_sd_card_inserted, mount_sd_card,
        open_sd_card_detection_event_notifier, set_enabled_auto_abort,
    };
    use ams_htcs::{Config, Sockets};
    use ams_mem::StaticHeap;
    use ams_os::thread::system::{
        TIO_SERVER_FILE_SERVER_HTCS_SERVER, TIO_SERVER_MAIN, TIO_SERVER_SD_CARD_OBSERVER,
    };
    use ams_os::thread::{self, ThreadOptions, ThreadStorage};
    use ams_os::{ClearMode, expect_success};
    use ams_runtime::exosphere::check_api_version;
    use ams_runtime::{SystemModule, system_module};
    use ams_sm::ServiceManager;
    use ams_tio_server::{DISPATCH_THREAD_COUNT, FileServer, MOUNT_NAME, RequestBuffers};

    #[global_allocator]
    static HEAP: StaticHeap<0x1_0000> = StaticHeap::new();

    static SOCKETS: Sockets = Sockets::new();
    /// One thread receives, and one at a time sends.
    #[doc(alias = "HtcsSocketCountMax")]
    const SESSION_COUNT: usize = 2;

    static BUFFERS: RequestBuffers = RequestBuffers::new();
    static SERVER: FileServer = FileServer::new(&BUFFERS, || mount_sd_card(MOUNT_NAME));

    const STACK_SIZE: usize = 0x4000;
    static SERVER_THREAD: ThreadStorage<STACK_SIZE> = ThreadStorage::new();
    static OBSERVER_THREAD: ThreadStorage<STACK_SIZE> = ThreadStorage::new();
    static DISPATCH_THREADS: [ThreadStorage<STACK_SIZE>; DISPATCH_THREAD_COUNT] =
        [const { ThreadStorage::new() }; _];

    struct TioServer;

    impl SystemModule for TioServer {
        fn initialize() {
            initialize_for_system();
            set_enabled_auto_abort(false);
            check_api_version();
        }

        fn main() {
            thread::current().set_name(TIO_SERVER_MAIN.name);
            let config = Config {
                session_count: SESSION_COUNT,
                ..Config::default()
            };
            expect_success(SOCKETS.open(&expect_success(ServiceManager::open()), &config));

            SERVER.set_inserted(is_sd_card_inserted());
            let options = TIO_SERVER_SD_CARD_OBSERVER.options();
            expect_success(OBSERVER_THREAD.spawn(&options, || observe_sd_card()));
            let options = ThreadOptions::new("dispatch", 21);
            for thread in &DISPATCH_THREADS {
                expect_success(thread.spawn(&options, || SERVER.dispatch()));
            }
            let options = TIO_SERVER_FILE_SERVER_HTCS_SERVER.options();
            expect_success(SERVER_THREAD.spawn(&options, || SERVER.run(&&SOCKETS))).join();
        }
    }

    #[doc(alias = "SdCardObserver")]
    fn observe_sd_card() {
        let notifier = expect_success(open_sd_card_detection_event_notifier());
        let event = expect_success(notifier.bind_event(ClearMode::Auto));
        loop {
            SERVER.set_inserted(is_sd_card_inserted());
            event.wait();
        }
    }

    system_module!(TioServer, name = "TioServer");
}

#[cfg(not(target_os = "horizon"))]
fn main() {}
