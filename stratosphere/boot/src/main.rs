// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

#![cfg_attr(target_os = "horizon", no_std, no_main)]
#![deny(unsafe_code)]

#[cfg(target_os = "horizon")]
extern crate alloc;

#[cfg(target_os = "horizon")]
mod boot_images;

#[cfg(target_os = "horizon")]
#[allow(unsafe_code)]
mod console;

#[cfg(target_os = "horizon")]
mod keys {
    include!(concat!(env!("OUT_DIR"), "/keys.rs"));
}

#[cfg(target_os = "horizon")]
mod horizon {
    use ams_common::FatalErrorContext;
    use ams_mem::StaticHeap;
    use ams_os::expect_success;
    use ams_os::thread::{self, system::BOOT_MAIN};
    use ams_pm::Shell;
    use ams_runtime::exosphere::check_api_version;
    use ams_runtime::{
        SystemModule, reboot_to_fatal_error, set_reboot_payload, system_module,
        update_target_firmware,
    };
    use ams_sm::ServiceManager;
    use ams_spl::{General, Spl};

    use crate::console::{self, Console, PAYLOAD};
    use crate::keys::UPDATER_CUSTOM_PUBLIC_KEY;

    #[global_allocator]
    static HEAP: StaticHeap<0x5000> = StaticHeap::new();

    struct Boot;

    impl SystemModule for Boot {
        fn main() {
            thread::current().set_name(BOOT_MAIN.name);
            assert!(!PAYLOAD.is_empty(), "built without a payload");
            let custom_public_key = UPDATER_CUSTOM_PUBLIC_KEY.as_ref();
            let custom_public_key =
                custom_public_key.expect("built without updater_custom_public_key");

            let services = expect_success(ServiceManager::open());
            ams_fs_client::initialize_for_system();
            ams_fs_client::set_enabled_auto_abort(false);
            let spl = expect_success(Spl::<General>::open(&services));
            expect_success(ams_boot::set_exact_version(&spl));
            update_target_firmware();
            check_api_version();
            expect_success(set_reboot_payload(PAYLOAD));

            let frame_buffer = console::take_frame_buffer();
            let clk_rst = console::clk_rst();
            let console =
                Console::open(&services, custom_public_key, &spl, &clk_rst, &frame_buffer);
            ams_boot::prepare_console(&console, frame_buffer);
            // The clock of the PWM controller stays on, so its driver must not be dropped.
            core::mem::forget(console);

            let process_manager = expect_success(Shell::open(&services));
            expect_success(process_manager.notify_boot_finished());
        }

        /// The module that shows other crashes may not run yet.
        fn handle_fatal_error(report: &FatalErrorContext) -> ! {
            if PAYLOAD.is_empty() {
                reboot_to_fatal_error(report);
            }
            console::reboot_with_report(report)
        }
    }

    system_module!(Boot, name = "boot");
}

#[cfg(not(target_os = "horizon"))]
fn main() {}
