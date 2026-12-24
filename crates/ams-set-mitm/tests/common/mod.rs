// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

#![allow(dead_code)]

use ams_mitm_core::{initialization, run_modules, set_up};
use ams_mitm_mock::{KEY_SOURCES, MockConsole};
use ams_ncm_types::SystemDataId;
use ams_os::Mutex;
use ams_pack::romfs::Tree;
use ams_set_mitm::MODULE;
use ams_settings::{BluetoothDevicesSettings, FirmwareVersion, SettingsItemKey, SettingsName};
use ams_sf::*;
use ams_sm::{MitmProcessInfo, ServiceName};
use ams_sm_mock::{MockServices, spawn};
use bytemuck::Zeroable;

interface! {
    pub trait IReal(0) => RealClient {
        [3] fn version(&self, version: OutStruct<'_, FirmwareVersion>) -> Result;
        [4] fn version2(&self, version: OutStruct<'_, FirmwareVersion>) -> Result;
        [11] fn set_devices(&self, devices: InArray<'_, BluetoothDevicesSettings>) -> Result;
        [12] fn devices(&self, devices: OutArray<'_, BluetoothDevicesSettings>) -> Result<i32>;
        [37] fn item_size(
            &self,
            name: InStruct<'_, SettingsName>,
            key: InStruct<'_, SettingsItemKey>,
        ) -> Result<u64>;
        [38] fn item(
            &self,
            name: InStruct<'_, SettingsName>,
            key: InStruct<'_, SettingsItemKey>,
            value: OutBuffer<'_>,
        ) -> Result<u64>;
        [47] fn quest_flag(&self) -> Result<bool>;
        [62] fn debug_mode_flag(&self) -> Result<bool>;
    }
}

/// The settings of the system.
#[derive(Default)]
pub struct Real {
    pub devices: Mutex<Vec<BluetoothDevicesSettings>>,
}

impl IReal for Real {
    fn version(&self, _: OutStruct<'_, FirmwareVersion>) -> Result {
        unreachable!()
    }

    fn version2(&self, _: OutStruct<'_, FirmwareVersion>) -> Result {
        unreachable!()
    }

    fn set_devices(&self, devices: InArray<'_, BluetoothDevicesSettings>) -> Result {
        *self.devices.lock() = devices.iter().collect();
        Ok(())
    }

    fn devices(&self, mut devices: OutArray<'_, BluetoothDevicesSettings>) -> Result<i32> {
        Ok(devices.copy_from(&self.devices.lock()) as i32)
    }

    fn item_size(
        &self,
        _: InStruct<'_, SettingsName>,
        _: InStruct<'_, SettingsItemKey>,
    ) -> Result<u64> {
        Ok(6)
    }

    fn item(
        &self,
        name: InStruct<'_, SettingsName>,
        key: InStruct<'_, SettingsItemKey>,
        mut value: OutBuffer<'_>,
    ) -> Result<u64> {
        let text = [name.read().as_bytes(), key.read().as_bytes()].join(&b'!');
        Ok(value.copy_from(&text) as u64)
    }

    fn quest_flag(&self) -> Result<bool> {
        Ok(true)
    }

    fn debug_mode_flag(&self) -> Result<bool> {
        Ok(true)
    }
}

pub static MANAGER: MockServices = MockServices::new();

/// Starts the program in front of the settings of the system.
pub fn start(console: &'static MockConsole, real: &'static Real) {
    static SERVER: ServerManager<1, 0x20, 0x100> = ServerManager::new();
    MANAGER.start();
    let real = Object::<dyn IReal>::from_static(real);
    MANAGER.serve(ServiceName::new("set:sys"), &SERVER, real);
    set_up(console, KEY_SOURCES);
    initialization::start_initialize();
    core::mem::forget(spawn(|| run_modules(&[&MODULE])));
}

pub fn connect(program_id: u64) -> RealClient<Session> {
    let client = MitmProcessInfo {
        program_id,
        ..MitmProcessInfo::default()
    };
    MANAGER
        .connect_as(ServiceName::new("set:sys"), client)
        .into()
}

pub fn version(display_version: &str) -> FirmwareVersion {
    let mut version = FirmwareVersion::zeroed();
    (version.major, version.minor, version.micro) = (20, 5, 0);
    (version.revision_major, version.revision_minor) = (4, 1);
    version.platform[..2].copy_from_slice(b"NX");
    version.display_version[..display_version.len()].copy_from_slice(display_version.as_bytes());
    version.display_title[..7].copy_from_slice(b"System ");
    version
}

pub fn add_version(console: &mut MockConsole, version: &FirmwareVersion) {
    let mut tree = Tree::default();
    tree.add_file("digest", vec![0xEE; 0x40]);
    tree.add_file("file", bytemuck::bytes_of(version).to_vec());
    let image = tree.build().unwrap();
    console
        .system_data
        .insert(SystemDataId::SYSTEM_VERSION, image);
}
