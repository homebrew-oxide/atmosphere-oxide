// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Decodes the JPEG files of screenshots for other programs.

#![cfg_attr(target_os = "horizon", no_std, no_main)]

#[cfg(target_os = "horizon")]
mod horizon {
    use ams_capsrv::{DecoderControlService, Server};
    use ams_jpegdec::SoftwareDecoder;
    use ams_mem::StaticHeap;
    use ams_os::expect_success;
    use ams_os::thread::system::JPEGDEC_MAIN;
    use ams_os::thread::{self, ThreadStorage};
    use ams_runtime::exosphere::check_api_version;
    use ams_runtime::{SystemModule, system_module};
    use ams_sm::ServiceManager;
    use ams_util::KIB;

    #[global_allocator]
    #[doc(alias = "JpegHeapSize")]
    static HEAP: StaticHeap<{ 96 * KIB }> = StaticHeap::new();

    static SERVICE: DecoderControlService<SoftwareDecoder> =
        DecoderControlService::new(SoftwareDecoder);
    static SERVER: Server = Server::new();
    /// The stack of the main thread, which `jpegdec.json` sets, is too small for the server.
    static SERVER_THREAD: ThreadStorage<0xC000> = ThreadStorage::new();

    fn run() {
        let services = expect_success(ServiceManager::open());
        expect_success(SERVICE.register(&SERVER, &services));
        SERVER.run();
    }

    struct JpegDecoder;

    impl SystemModule for JpegDecoder {
        fn initialize() {
            check_api_version();
        }

        fn main() {
            thread::current().set_name(JPEGDEC_MAIN.name);
            expect_success(SERVER_THREAD.spawn(&JPEGDEC_MAIN.options(), run)).join();
        }
    }

    system_module!(JpegDecoder, name = "jpegdec");
}

#[cfg(not(target_os = "horizon"))]
fn main() {}
