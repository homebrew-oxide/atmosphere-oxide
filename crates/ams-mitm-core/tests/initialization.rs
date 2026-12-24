// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What happens on the SD card when the console starts.

use ams_fs::OpenMode;
use ams_mitm_core::*;
use ams_mitm_mock::{KEY_SOURCES, MockConsole, emummc_partition};
use ams_ncm_types::ProgramId;
use ams_results::fs;
use ams_spl::KeySource;
use ams_svc_user::simulation;

const SETTINGS: &str =
    "[atmosphere]\nenable_dns_mitm = u8!0x0\npower_menu_reboot_function = str!RCM";

/// The keys of the partitions, and in which order they are in the file.
fn bis_keys(console: &MockConsole) -> Vec<u8> {
    let source = KeySource([0x22; 0x10]);
    let specific = [0, 1].map(|which| {
        let key = console.generate_specific_aes_key(&source, 5, which);
        key.unwrap().0
    });
    let others = [1, 1, 4].map(|option| {
        let kek = console.generate_aes_kek(&KeySource([0x11; 0x10]), 5, option);
        let key = console.generate_aes_key(&kek.unwrap(), &source).unwrap().0;
        [key, key].concat()
    });
    [specific.concat(), others.concat()].concat()
}

#[test]
fn prepares_the_sd_card() {
    let mut console = MockConsole::new();
    console.emummc = Some(emummc_partition(0x12));
    console.is_recovery_boot = true;
    console
        .sd_card
        .add("/atmosphere/config/system_settings.ini", SETTINGS)
        .add("/atmosphere/reboot_payload.bin", b"payload")
        .add("/atmosphere/contents/0100000000001000/romfs/file", b"")
        .add("/atmosphere/contents/0100000000001001/romfs.bin", b"")
        .add("/atmosphere/contents/0100000000001002/exefs.nsp", b"")
        .add("/emummc/Nintendo_0012/Nintendo/Contents/private", b"moves")
        .add("/emummc/Nintendo_0012/Nintendo/Contents/private1", b"old")
        .add("/emummc/Nintendo_0012/Contents/private1", b"stays");
    let console: &'static MockConsole = Box::leak(Box::new(console));

    simulation::run(|| {
        set_up(console, KEY_SOURCES);
        assert!(!is_initialized());
        assert_eq!(sd_card::file_system().err(), Some(fs::SD_CARD_NOT_PRESENT));
        initialization::start_initialize();
        wait_initialized();
        assert!(is_initialized());

        let files = &console.sd_card;
        let path = sd_card::atmosphere_path("/reboot_payload.bin").unwrap();
        assert!(sd_card::has_file(path.as_path()));
        let file = sd_card::file_system().unwrap();
        let file = file.open_file(path.as_path(), OpenMode::READ).unwrap();
        assert_eq!(file.size(), Ok(7));
        let has_romfs = [0x1000, 0x1001, 0x1002]
            .map(|id| sd_card::has_romfs_content(ProgramId(0x0100_0000_0000_0000 + id)));
        assert_eq!(has_romfs, [true, true, false]);

        // Nothing in the calibration data tells whose they are, so a hash of them has to do.
        let folder = "/atmosphere/automatic_backups";
        let backup = files.get(&format!("{folder}/INVALID_PRODINFO_C3502047.bin"));
        assert_eq!(backup.unwrap(), [0; 0x8000]);
        let keys = files.get(&format!("{folder}/C3502047_BISKEYS.bin"));
        assert_eq!(keys.unwrap(), bis_keys(console));

        let folder = "/emummc/Nintendo_0012";
        let get = |name: &str| files.get(&format!("{folder}/{name}"));
        assert_eq!(get("Contents/private").unwrap(), b"moves");
        assert_eq!(get("Contents/private1").unwrap(), b"stays");
        assert_eq!(get("Nintendo/Contents/private1"), None);

        assert!(!settings::is_enabled("enable_dns_mitm"));
        assert!(settings::is_enabled("dmnt_cheats_enabled_by_default"));
        assert!(reboot::is_reboot_managed());
        reboot::reboot_system(console);
        assert_eq!(console.reboots(), [RebootTarget::Rcm]);

        assert!(!prodinfo::should_read_blank_calibration_binary());
        assert!(!prodinfo::is_write_to_calibration_binary_allowed());
        let mut noise = [0; 0x10];
        prodinfo::read_fake_secure_backup(0xBFF0, &mut noise).unwrap();
        assert_ne!(noise, [0; 0x10]);
        prodinfo::write_fake_secure_backup(0xBFF0, &[7; 0x10]).unwrap();
        prodinfo::read_fake_secure_backup(0xBFF0, &mut noise).unwrap();
        assert_eq!(noise, [7; 0x10]);
        let result = prodinfo::read_fake_secure_backup(0xBFF1, &mut noise);
        assert_eq!(result, Err(fs::OUT_OF_RANGE));
    });
}
