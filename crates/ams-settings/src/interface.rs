// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_sf::{
    InArray, InStruct, OutArray, OutBuffer, OutCopyHandle, OutPointerArray, OutStruct, Result,
    interface,
};

use crate::{
    BluetoothDevicesSettings, ConfigurationId1, ErrorReportSharePermission, FirmwareVersion,
    LanguageCode, PlatformRegion, ProductModel, RegionCode, SerialNumber, SettingsItemKey,
    SettingsName,
};

interface! {
    /// `set`
    pub trait ISettings(0) => SettingsClient {
        [0] fn get_language_code(&self) -> Result<LanguageCode>;
        [1, V1_0_0..=V3_0_2] fn get_available_language_codes_deprecated(
            &self,
            codes: OutPointerArray<'_, LanguageCode>,
        ) -> Result<i32>;
        [2, V4_0_0..] fn make_language_code(&self, language: i32) -> Result<LanguageCode>;
        [3] fn get_available_language_code_count_deprecated(&self) -> Result<i32>;
        [4] fn get_region_code(&self) -> Result<RegionCode>;
        [5, V4_0_0..] fn get_available_language_codes(&self, codes: OutArray<'_, LanguageCode>)
            -> Result<i32>;
        [6, V4_0_0..] fn get_available_language_code_count(&self) -> Result<i32>;
        /// Returns whether the console shows games in a shop.
        [8, V5_0_0..] fn get_quest_flag(&self) -> Result<bool>;
    }
}

interface! {
    /// `set:sys`
    pub trait ISystemSettings(0) => SystemSettingsClient {
        /// Before 3.0.0, or for programs that must not see the revision.
        [3] fn get_firmware_version(&self, version: OutStruct<'_, FirmwareVersion>) -> Result;
        [4, V3_0_0..] fn get_firmware_version2(&self, version: OutStruct<'_, FirmwareVersion>)
            -> Result;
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
            name: InStruct<'_, SettingsName>,
            key: InStruct<'_, SettingsItemKey>,
            value: OutBuffer<'_>,
        ) -> Result<u64>;
        [47] fn get_quest_flag(&self) -> Result<bool>;
        [62] fn get_debug_mode_flag(&self) -> Result<bool>;
        [68] fn get_serial_number(&self) -> Result<SerialNumber>;
        [79] fn get_product_model(&self) -> Result<ProductModel>;
        [93] fn acquire_fatal_dirty_flag_event_handle(&self) -> Result<OutCopyHandle>;
        [94] fn get_fatal_dirty_flags(&self) -> Result<[u64; 2]>;
        [115, V3_0_0..] fn get_in_repair_process_enable_flag(&self) -> Result<bool>;
        [124, V4_0_0..] fn get_error_report_share_permission(&self)
            -> Result<ErrorReportSharePermission>;
        [141, V5_0_0..] fn get_requires_run_repair_time_reviser(&self) -> Result<bool>;
        [183, V9_0_0..] fn get_platform_region(&self) -> Result<PlatformRegion>;
    }
}

interface! {
    /// `set:cal`
    pub trait IFactorySettings(0) => FactorySettingsClient {
        [1] fn get_configuration_id1(&self) -> Result<ConfigurationId1>;
        [9] fn get_serial_number(&self) -> Result<SerialNumber>;
    }
}
