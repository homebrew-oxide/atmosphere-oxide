// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Clients of `set:sys` ask for the version of the system and for settings.

mod common;

use ams_mitm_mock::{MockConsole, emummc_partition};
use ams_ncm_types::{SystemAppletId, SystemProgramId};
use ams_settings::{FirmwareVersion, SettingsItemKey, SettingsName};
use ams_svc_user::simulation;
use bytemuck::Zeroable;

use common::*;

#[test]
fn settings_come_from_the_sd_card() {
    let mut console = MockConsole::new();
    let system = version("20.5.0");
    add_version(&mut console, &system);
    console.emummc = Some(emummc_partition(1));
    console.sd_card.add(
        "/atmosphere/config/system_settings.ini",
        "[atmosphere]\nenable_am_debug_mode = u8!0x0\n[example]\ntext = str!12345",
    );
    let console = Box::leak(Box::new(console));
    let real: &'static Real = Box::leak(Box::default());

    simulation::run(|| {
        start(console, real);

        let mut atmosphere = system;
        atmosphere.display_version = *b"20.5.0|AMS 1.2.3|E\0\0\0\0\0\0";
        for (program_id, expected) in [
            (SystemAppletId::QLAUNCH.0, &atmosphere),
            (SystemAppletId::MAINTENANCE_MENU.0, &atmosphere),
            (SystemProgramId::AM.0, &system),
            (0x0100_0000_0001_0000, &system),
        ] {
            let client = connect(program_id);
            let mut version = FirmwareVersion::zeroed();
            client.version2(&mut version).unwrap();
            assert_eq!(bytemuck::bytes_of(&version), bytemuck::bytes_of(expected));
            // The older command hides the revision.
            client.version(&mut version).unwrap();
            let mut expected = *expected;
            (expected.revision_major, expected.revision_minor) = (0, 0);
            assert_eq!(bytemuck::bytes_of(&version), bytemuck::bytes_of(&expected));
        }

        let client = connect(SystemProgramId::NS.0);
        let item = |name: &str, key: &str, size: usize| {
            let (name, key) = (SettingsName::new(name), SettingsItemKey::new(key));
            let mut value = vec![0; size];
            let read = client.item(&name, &key, &mut value).unwrap();
            value.truncate(read as usize);
            (client.item_size(&name, &key).unwrap(), value)
        };
        assert_eq!(item("example", "text", 0x100), (6, b"12345\0".to_vec()));
        assert_eq!(item("example", "text", 3), (6, b"123".to_vec()));
        assert_eq!(item("eupld", "upload_enabled", 1), (1, vec![0]));
        // The system knows all others, even without valid names.
        assert_eq!(item("example", "a", 0x100), (6, b"example!a".to_vec()));
        assert_eq!(item("Example", "text", 0x100).1, b"Example!text");
        assert_eq!(item("example", "text", 0), (6, vec![]));

        assert_eq!(client.quest_flag(), Ok(true));
        assert_eq!(client.debug_mode_flag(), Ok(true));
        assert_eq!(connect(SystemProgramId::AM.0).debug_mode_flag(), Ok(false));

        // Nobody wants the Bluetooth devices on the SD card.
        client.set_devices(&[Zeroable::zeroed(); 2]).unwrap();
        assert_eq!(client.devices(&mut [Zeroable::zeroed(); 3]), Ok(2));
        assert_eq!(
            console.sd_card.get("/atmosphere/bluetooth_devices.db"),
            None
        );
    });
}
