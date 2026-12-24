// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The server in front of `set:sys`.

use alloc::vec;

use ams_diag::log;
use ams_mitm_core::settings;
use ams_ncm_types::SystemProgramId;
use ams_results::sf;
use ams_results::sm::mitm::SHOULD_FORWARD_TO_SESSION;
use ams_settings::{
    BluetoothDevicesSettings, FirmwareVersion, SettingsItemKey, SettingsName, SystemSettingsClient,
};
use ams_sf::{
    AnyObject, Cmif, ForwardSession, InArray, InStruct, Object, ObjectPool, OutArray, OutBuffer,
    OutStruct, Result, mitm_interface,
};
use ams_sm::{MitmProcessInfo, ServiceName};

use crate::{FORWARDS, MAX_SESSIONS, bluetooth, firmware};

pub(crate) const NAME: ServiceName = ServiceName::new("set:sys");

mitm_interface! {
    pub trait ISetSysMitmInterface(0x0E82_ED13) => SetSysMitmInterfaceClient {
        [3] fn get_firmware_version(&self, version: OutStruct<'_, FirmwareVersion>) -> Result;
        [4] fn get_firmware_version2(&self, version: OutStruct<'_, FirmwareVersion>) -> Result;
        [11] fn set_bluetooth_devices_settings(
            &self,
            settings: InArray<'_, BluetoothDevicesSettings>,
        ) -> Result;
        [12] fn get_bluetooth_devices_settings(
            &self,
            settings: OutArray<'_, BluetoothDevicesSettings>,
        ) -> Result<i32>;
        [37] fn get_settings_item_value_size(
            &self,
            name: InStruct<'_, SettingsName>,
            key: InStruct<'_, SettingsItemKey>,
        ) -> Result<u64>;
        [38] fn get_settings_item_value(
            &self,
            value: OutBuffer<'_>,
            name: InStruct<'_, SettingsName>,
            key: InStruct<'_, SettingsItemKey>,
        ) -> Result<u64>;
        [62] fn get_debug_mode_flag(&self) -> Result<bool>;
    }
}

#[doc(alias = "SetSysMitmService")]
struct Service {
    real: Object<ForwardSession>,
    client: MitmProcessInfo,
}

impl Service {
    fn real(&self) -> SystemSettingsClient<Object<ForwardSession>> {
        self.real.clone().into()
    }
}

/// Returns whether the list of Bluetooth devices is on the SD card.
#[doc(alias = "IsExternalBluetoothDatabaseEnabled")]
fn has_bluetooth_database() -> bool {
    settings::is_enabled("enable_external_bluetooth_db")
}

impl ISetSysMitmInterface for Service {
    fn get_firmware_version(&self, mut version: OutStruct<'_, FirmwareVersion>) -> Result {
        let mut value = firmware::version_for(self.client.program_id);
        value.revision_major = 0;
        value.revision_minor = 0;
        version.write(&value);
        Ok(())
    }

    fn get_firmware_version2(&self, mut version: OutStruct<'_, FirmwareVersion>) -> Result {
        version.write(&firmware::version_for(self.client.program_id));
        Ok(())
    }

    fn set_bluetooth_devices_settings(
        &self,
        settings: InArray<'_, BluetoothDevicesSettings>,
    ) -> Result {
        if !has_bluetooth_database() {
            return Err(SHOULD_FORWARD_TO_SESSION);
        }
        let mut devices = bluetooth::allocate(settings.len())?;
        settings.copy_to(&mut devices);
        bluetooth::back_up(&devices);
        self.real().set_bluetooth_devices_settings(&devices)
    }

    fn get_bluetooth_devices_settings(
        &self,
        mut settings: OutArray<'_, BluetoothDevicesSettings>,
    ) -> Result<i32> {
        if !has_bluetooth_database() {
            return Err(SHOULD_FORWARD_TO_SESSION);
        }
        let devices = match bluetooth::load(settings.len()) {
            Ok(Some(devices)) => devices,
            Ok(None) => {
                let mut devices = bluetooth::allocate(settings.len())?;
                let count = self.real().get_bluetooth_devices_settings(&mut devices)?;
                devices.truncate(usize::try_from(count).unwrap_or(0));
                bluetooth::back_up(&devices);
                devices
            }
            Err(error) => {
                log!("cannot read the Bluetooth devices: {error}");
                return Err(SHOULD_FORWARD_TO_SESSION);
            }
        };
        Ok(settings.copy_from(&devices) as i32)
    }

    fn get_settings_item_value_size(
        &self,
        name: InStruct<'_, SettingsName>,
        key: InStruct<'_, SettingsItemKey>,
    ) -> Result<u64> {
        let size = settings::sd_card_item_size(name.read().as_bytes(), key.read().as_bytes());
        size.map(|size| size as u64)
            .map_err(|_| SHOULD_FORWARD_TO_SESSION)
    }

    fn get_settings_item_value(
        &self,
        mut value: OutBuffer<'_>,
        name: InStruct<'_, SettingsName>,
        key: InStruct<'_, SettingsItemKey>,
    ) -> Result<u64> {
        let (name, key) = (name.read(), key.read());
        let mut read = || {
            let size = settings::sd_card_item_size(name.as_bytes(), key.as_bytes())?;
            let mut item = vec![0; size.min(value.len())];
            settings::read_sd_card_item(name.as_bytes(), key.as_bytes(), &mut item)?;
            Ok(value.copy_from(&item) as u64)
        };
        read().map_err(|_: ams_results::Error| SHOULD_FORWARD_TO_SESSION)
    }

    fn get_debug_mode_flag(&self) -> Result<bool> {
        if self.client.program_id != SystemProgramId::AM.0 {
            return Err(SHOULD_FORWARD_TO_SESSION);
        }
        Ok(settings::is_enabled("enable_am_debug_mode"))
    }
}

pub(crate) fn accept() -> Result<(AnyObject<Cmif>, Object<ForwardSession>)> {
    static SERVICES: ObjectPool<Service, MAX_SESSIONS> = ObjectPool::new();
    let (client, real) = ams_mitm::acknowledge(NAME, &FORWARDS)?;
    let service = Service {
        real: real.clone(),
        client,
    };
    let service: Object<dyn ISetSysMitmInterface> = SERVICES
        .insert(service)
        .ok_or(sf::hipc::OUT_OF_SESSION_MEMORY)?;
    Ok((service.into(), real))
}
