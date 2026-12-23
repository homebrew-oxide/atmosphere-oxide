// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use ams_os::{ClearMode, KernelEvent, expect_success, target_firmware};
use ams_results::{Result, settings, svc};
use ams_sf::{Session, TargetFirmware};
use ams_sm::{ServiceManager, ServiceName};
use bytemuck::Pod;

use crate::interface::*;
use crate::{
    BluetoothDevicesSettings, ConfigurationId1, ErrorReportSharePermission, FirmwareVersion,
    LanguageCode, PlatformRegion, ProductModel, SerialNumber, SettingsItemKey, SettingsName,
    SystemRegionCode,
};

macro_rules! sessions {
    ($($(#[$meta:meta])* $name:ident: $service:literal, $client:ident;)+) => {$(
        $(#[$meta])*
        pub struct $name {
            session: Session,
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_tuple(stringify!($name)).field(&self.session).finish()
            }
        }

        impl $name {
            pub fn open(services: &ServiceManager) -> Result<Self> {
                Session::new(services.get_service(ServiceName::new($service))?)
                    .map(Self::from_session)
            }

            /// Uses a session of the service that is already open.
            pub const fn from_session(session: Session) -> Self {
                Self { session }
            }

            /// Returns the client for the commands of the service.
            pub fn commands(&self) -> $client<&Session> {
                $client::from(&self.session)
            }
        }
    )+};
}

sessions! {
    /// A session of `set`, which every program may use.
    #[doc(alias = "setInitialize")]
    Settings: "set", SettingsClient;
    /// A session of `set:sys`.
    ///
    /// ```no_run
    /// use ams_settings::{SettingsItemKey, SettingsName, SystemSettings};
    /// use ams_sm::ServiceManager;
    ///
    /// # fn main() -> ams_sf::Result {
    /// let settings = SystemSettings::open(&ServiceManager::open()?)?;
    /// let version = settings.firmware_version()?.target_firmware();
    /// let name = SettingsName::new("fatal");
    /// let key = SettingsItemKey::new("quest_reboot_interval_second");
    /// let seconds: u64 = settings.item(&name, &key)?;
    /// # Ok(())
    /// # }
    /// ```
    #[doc(alias = "setsysInitialize")]
    SystemSettings: "set:sys", SystemSettingsClient;
    /// A session of `set:cal`, which has the data that the factory stored.
    #[doc(alias = "setcalInitialize")]
    FactorySettings: "set:cal", FactorySettingsClient;
}

impl Settings {
    #[doc(alias = "setGetLanguageCode")]
    pub fn language_code(&self) -> Result<LanguageCode> {
        self.commands().get_language_code()
    }

    #[doc(alias("setGetRegionCode", "settings::system::GetRegionCode"))]
    pub fn region_code(&self) -> Result<SystemRegionCode> {
        let region = self.commands().get_region_code()?;
        Ok(SystemRegionCode(region.0))
    }
}

impl SystemSettings {
    #[doc(alias = "GetFirmwareVersion")]
    pub fn firmware_version(&self) -> Result<FirmwareVersion> {
        let mut version = bytemuck::Zeroable::zeroed();
        // The older command does not give the revision to the client.
        match target_firmware() >= TargetFirmware::V3_0_0 {
            true => self.commands().get_firmware_version2(&mut version)?,
            false => self.commands().get_firmware_version(&mut version)?,
        }
        Ok(version)
    }

    #[doc(alias = "settings::fwdbg::IsDebugModeEnabled")]
    pub fn is_debug_mode_enabled(&self) -> Result<bool> {
        self.commands().get_debug_mode_flag()
    }

    /// Returns the size of a setting for developers.
    #[doc(alias = "settings::fwdbg::GetSettingsItemValueSize")]
    pub fn item_size(&self, name: &SettingsName, key: &SettingsItemKey) -> Result<usize> {
        let size = self.commands().get_settings_item_value_size(name, key)?;
        Ok(size as usize)
    }

    /// Copies a setting for developers, or the start of it, and returns the number of bytes.
    #[doc(alias = "settings::fwdbg::GetSettingsItemValue")]
    pub fn read_item(
        &self,
        name: &SettingsName,
        key: &SettingsItemKey,
        value: &mut [u8],
    ) -> Result<usize> {
        let size = self.commands().get_settings_item_value(name, key, value)?;
        Ok(size as usize)
    }

    /// Returns a setting for developers that is a number or another plain value.
    ///
    /// # Panics
    ///
    /// If the setting has another size.
    pub fn item<T: Pod>(&self, name: &SettingsName, key: &SettingsItemKey) -> Result<T> {
        let mut value = T::zeroed();
        let size = self.read_item(name, key, bytemuck::bytes_of_mut(&mut value))?;
        assert_eq!(size, size_of::<T>(), "{name:?} {key:?} has another type");
        Ok(value)
    }

    #[doc(alias = "settings::system::GetSerialNumber")]
    pub fn serial_number(&self) -> Result<SerialNumber> {
        self.commands().get_serial_number()
    }

    #[doc(alias = "GetProductModel")]
    pub fn product_model(&self) -> Result<ProductModel> {
        self.commands().get_product_model()
    }

    /// Returns whether the console shows games in a shop.
    #[doc(alias = "setsysGetQuestFlag")]
    pub fn is_quest(&self) -> Result<bool> {
        self.commands().get_quest_flag()
    }

    /// Returns where the console may get services from, which is a choice since 9.0.0.
    #[doc(alias = "GetPlatformRegion")]
    pub fn platform_region(&self) -> Result<PlatformRegion> {
        if target_firmware() < TargetFirmware::V9_0_0 {
            return Ok(PlatformRegion::GLOBAL);
        }
        self.commands().get_platform_region()
    }

    /// Only exists since 4.0.0.
    #[doc(alias = "GetErrorReportSharePermission")]
    pub fn error_report_share_permission(&self) -> Result<ErrorReportSharePermission> {
        self.commands().get_error_report_share_permission()
    }

    /// Returns whether the console is in repair. Only exists since 3.0.0.
    #[doc(alias = "setsysGetInRepairProcessEnableFlag")]
    pub fn is_in_repair(&self) -> Result<bool> {
        self.commands().get_in_repair_process_enable_flag()
    }

    /// Returns whether the clock needs a correction after a repair. Only exists since 5.0.0.
    #[doc(alias = "setsysGetRequiresRunRepairTimeReviser")]
    pub fn requires_repair_time_reviser(&self) -> Result<bool> {
        self.commands().get_requires_run_repair_time_reviser()
    }

    /// Returns the event for changes of settings that the screen of fatal errors shows.
    #[doc(alias = "setsysAcquireFatalDirtyFlagEventHandle")]
    pub fn fatal_dirty_event(&self) -> Result<KernelEvent> {
        let handle = self.commands().acquire_fatal_dirty_flag_event_handle()?;
        let handle = handle.ok_or(svc::INVALID_HANDLE)?;
        Ok(KernelEvent::from_handles(
            Some(handle),
            None,
            ClearMode::Manual,
        ))
    }

    /// Returns which settings changed since the last call. Bit 0 is the language.
    #[doc(alias = "setsysGetFatalDirtyFlags")]
    pub fn fatal_dirty_flags(&self) -> Result<[u64; 2]> {
        self.commands().get_fatal_dirty_flags()
    }

    /// Copies as many as there is space for and returns their number.
    #[doc(alias = "setsysGetBluetoothDevicesSettings")]
    pub fn bluetooth_devices(&self, devices: &mut [BluetoothDevicesSettings]) -> Result<usize> {
        let count = self.commands().get_bluetooth_devices_settings(devices)?;
        Ok(usize::try_from(count).unwrap_or(0))
    }

    #[doc(alias = "setsysSetBluetoothDevicesSettings")]
    pub fn set_bluetooth_devices(&self, devices: &[BluetoothDevicesSettings]) -> Result {
        self.commands().set_bluetooth_devices_settings(devices)
    }
}

impl FactorySettings {
    #[doc(alias = "GetConfigurationId1")]
    pub fn configuration_id1(&self) -> Result<ConfigurationId1> {
        self.commands().get_configuration_id1()
    }

    /// Fails if the data of the factory is damaged. Other errors abort.
    #[doc(alias = "settings::factory::GetSerialNumber")]
    pub fn serial_number(&self) -> Result<SerialNumber> {
        match self.commands().get_serial_number() {
            Err(
                error @ (settings::CALIBRATION_DATA_FILE_SYSTEM_CORRUPTED
                | settings::CALIBRATION_DATA_CRC_ERROR),
            ) => Err(error),
            result => Ok(expect_success(result)),
        }
    }
}
