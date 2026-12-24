// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The Bluetooth devices are on the SD card.

mod common;

use ams_mitm_mock::MockConsole;
use ams_os::set_target_firmware;
use ams_results::fs;
use ams_settings::BluetoothDevicesSettings;
use ams_sf::{Session, TargetFirmware};
use ams_svc_user::simulation;
use bytemuck::{Zeroable, bytes_of};

use common::*;

const PATH: &str = "/atmosphere/bluetooth_devices.db";

fn device(number: u8, name: &[u8], name2: &[u8]) -> BluetoothDevicesSettings {
    let mut device = BluetoothDevicesSettings::zeroed();
    device.address = [number; 6];
    device.link_key = [number; 0x10];
    device.name[..name.len()].copy_from_slice(name);
    device.name2[..name2.len()].copy_from_slice(name2);
    device
}

fn file(count: u64, devices: &[BluetoothDevicesSettings]) -> Vec<u8> {
    [&count.to_le_bytes(), bytemuck::cast_slice(devices)].concat()
}

fn devices(client: &RealClient<Session>, max_count: usize) -> Vec<BluetoothDevicesSettings> {
    let mut devices = vec![BluetoothDevicesSettings::zeroed(); max_count];
    let count = client.devices(&mut devices).unwrap();
    devices.truncate(count as usize);
    devices
}

#[track_caller]
fn assert_same(actual: &[BluetoothDevicesSettings], expected: &[BluetoothDevicesSettings]) {
    assert_eq!(actual.len(), expected.len());
    for (actual, expected) in actual.iter().zip(expected) {
        assert_eq!(bytes_of(actual), bytes_of(expected));
    }
}

#[test]
fn all_systems_share_the_devices() {
    let console = MockConsole::new();
    console.sd_card.add(
        "/atmosphere/config/system_settings.ini",
        "[atmosphere]\nenable_external_bluetooth_db = u8!0x1",
    );
    let console: &'static MockConsole = Box::leak(Box::new(console));
    let real: &'static Real = Box::leak(Box::default());
    let old = [device(1, b"Left", b""), device(2, b"Right", b"")];
    let new = [device(1, b"", b"Left"), device(2, b"", b"Right")];
    *real.devices.lock() = old.to_vec();

    simulation::run(|| {
        set_target_firmware(TargetFirmware::V12_0_0);
        start(console, real);
        let client = connect(0);

        // The file starts with what the system knows.
        assert_same(&devices(&client, 10), &old);
        assert_eq!(console.sd_card.get(PATH), Some(file(2, &new)));
        real.devices.lock().clear();
        assert_same(&devices(&client, 10), &old);
        // The newest devices are at the end.
        assert_same(&devices(&client, 1), &old[1..]);

        set_target_firmware(TargetFirmware::V13_0_0);
        assert_same(&devices(&client, 10), &new);
        let long = [device(3, b"", &[b'x'; 0xF0])];
        client.set_devices(&long).unwrap();
        assert_same(&real.devices.lock(), &long);
        assert_eq!(console.sd_card.get(PATH), Some(file(1, &long)));

        set_target_firmware(TargetFirmware::V12_0_0);
        let short = [device(3, &[b'x'; 0x1F], b"")];
        assert_same(&devices(&client, 10), &short);

        // The system answers if the file is damaged.
        for damaged in [vec![], file(2, &long), file(u64::MAX, &long)] {
            console.sd_card.add(PATH, damaged);
            assert_same(&devices(&client, 10), &long);
        }
        // And also without an SD card.
        console
            .sd_card
            .set_failure(Some(fs::SD_CARD_ACCESS_FAILED.into()));
        assert_same(&devices(&client, 10), &long);
        client.set_devices(&old).unwrap();
        assert_same(&devices(&client, 10), &old);
        console.sd_card.set_failure(None);

        client.set_devices(&old).unwrap();
        assert_eq!(console.sd_card.get(PATH), Some(file(2, &new)));
    });
}
