// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The console starts with an SD card that has an error everywhere.

use ams_mitm_core::*;
use ams_mitm_mock::{KEY_SOURCES, MockConsole, emummc_partition};
use ams_results::fs;
use ams_svc_user::simulation;

#[test]
fn starts_with_a_broken_sd_card() {
    let mut console = MockConsole::new();
    console.emummc = Some(emummc_partition(1));
    console.is_mariko = true;
    let wrong = "/emummc/Nintendo_0001/Nintendo/Contents/private";
    console.sd_card.add(wrong, b"key");
    console
        .sd_card
        .set_failure(Some(fs::SD_CARD_ACCESS_FAILED.into()));
    let console: &'static MockConsole = Box::leak(Box::new(console));

    simulation::run(|| {
        set_up(console, KEY_SOURCES);
        initialization::start_initialize();
        wait_initialized();
        assert!(settings::is_enabled("enable_dns_mitm"));
        // This processor cannot start payloads.
        reboot::reboot_system(console);
        assert_eq!(console.reboots(), [RebootTarget::Pmic]);
        assert_eq!(console.iram(), []);
        console.sd_card.set_failure(None);
        assert_eq!(console.sd_card.get(wrong).unwrap(), b"key");
    });
}
