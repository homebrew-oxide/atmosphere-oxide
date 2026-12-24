// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! `ams_mitm` stands between the services of the system and their clients.
//!
//! Every module has a thread of its own and one line in [`MODULES`].

#![cfg_attr(target_os = "horizon", no_std, no_main)]
#![deny(unsafe_code)]

#[cfg(target_os = "horizon")]
mod archives;
mod pm;

#[cfg_attr(
    not(target_os = "horizon"),
    allow(dead_code, reason = "only the console needs all keys")
)]
mod keys {
    include!(concat!(env!("OUT_DIR"), "/keys.rs"));
}

use ams_mitm_core::{BisKeySources, Module, run_modules};
use ams_os::expect_success;
use ams_runtime::{SystemModule, system_module};
use ams_svc_user::{connect_to_named_port, manage_named_port};

#[cfg(target_os = "horizon")]
#[global_allocator]
static HEAP: ams_mem::StaticHeap<{ 12 << 20 }> = ams_mem::StaticHeap::new();

#[doc(alias = "g_module_definitions")]
static MODULES: [&Module; 8] = [
    &ams_fs_mitm::MODULE,
    &ams_set_mitm::MODULE,
    &ams_bpc_mitm::MODULE,
    &ams_bpc_mitm::AMS_MODULE,
    &ams_ns_mitm::MODULE,
    &ams_dns_mitm::MODULE,
    &ams_sysupdater::MODULE,
    &pm::MODULE,
];

/// Takes the only session of a port, so that other programs can see that this one runs.
fn announce() {
    let port = expect_success(manage_named_port(c"ams", 1));
    let session = expect_success(connect_to_named_port(c"ams"));
    core::mem::forget((port, session));
}

struct AmsMitm;

impl SystemModule for AmsMitm {
    fn initialize() {
        let key_sources = BisKeySources {
            kek: keys::AMS_MITM_BIS_KEK_SOURCE.expect("built without ams_mitm_bis_kek_source"),
            keys: keys::AMS_MITM_BIS_KEY_SOURCES.expect("built without ams_mitm_bis_key_sources"),
        };
        #[cfg(target_os = "horizon")]
        {
            ams_fs_client::initialize_for_system();
            ams_fs_client::set_enabled_auto_abort(false);
            ams_runtime::exosphere::check_api_version();
            ams_mitm_core::set_up(&ams_mitm_core::Horizon, key_sources);
        }
        #[cfg(not(target_os = "horizon"))]
        let _ = key_sources;
    }

    fn main() {
        announce();
        #[cfg(target_os = "horizon")]
        expect_success(archives::set_up());
        run_modules(&MODULES);
    }

    /// The port that other modules report crashes to is in this program, so it must not use that.
    #[cfg(target_os = "horizon")]
    fn handle_fatal_error(report: &ams_common::FatalErrorContext) -> ! {
        ams_mitm_core::reboot::reboot_to_fatal_error(&ams_mitm_core::Horizon, report);
        loop {
            core::hint::spin_loop();
        }
    }
}

system_module!(AmsMitm, name = "ams_mitm");
