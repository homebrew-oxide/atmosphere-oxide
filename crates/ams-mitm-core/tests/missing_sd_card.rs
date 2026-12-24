// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The console starts without an SD card, with the defaults.

use ams_mitm_core::*;
use ams_mitm_mock::{KEY_SOURCES, MockConsole, emummc_partition};
use ams_ncm_types::ProgramId;
use ams_results::fs;
use ams_svc_user::simulation;

#[test]
fn starts_without_the_sd_card() {
    let mut console = MockConsole::new();
    console.sd_card_error = Some(fs::SD_CARD_NOT_PRESENT);
    console.emummc = Some(emummc_partition(1));
    console.blanks_prodinfo = true;
    let console: &'static MockConsole = Box::leak(Box::new(console));

    simulation::run(|| {
        set_up(console, KEY_SOURCES);
        initialization::start_initialize();
        wait_initialized();
        assert!(!sd_card::has_romfs_content(ProgramId(1)));
        assert!(!SD_CARD.has_global_flag("any"));
        assert!(settings::is_enabled("enable_dns_mitm"));

        let mut serial_number = [0; 15];
        prodinfo::read_blank_calibration_binary(0x250, &mut serial_number).unwrap();
        assert_eq!(&serial_number, b"XAW00000000000\0");
        prodinfo::write_blank_calibration_binary(0x250, b"XYZ").unwrap();
        prodinfo::read_blank_calibration_binary(0x250, &mut serial_number).unwrap();
        assert_eq!(&serial_number, b"XYZ00000000000\0");
    });
}
