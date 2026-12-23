// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_fs::{GameCardErrorReportInfo, GameCardHandle, StorageErrorInfo};
use ams_sf::{OutBuffer, OutCopyHandle, Result, interface};

interface! {
    /// The SD card, the built-in storage and the game card as devices.
    pub trait IDeviceOperator(0x1484_E21C) => DeviceOperatorClient {
        [0] fn is_sd_card_inserted(&self) -> Result<bool>;
        /// Returns an [`SdCardSpeedMode`](ams_fs::SdCardSpeedMode).
        #[doc(alias = "GetSdCardSpeedMode")]
        [1] fn sd_card_speed_mode(&self) -> Result<i64>;
        #[doc(alias = "GetSdCardCid")]
        [2] fn sd_card_cid(&self, buffer: OutBuffer<'_>, size: i64) -> Result;
        #[doc(alias = "GetSdCardUserAreaSize")]
        [3] fn sd_card_user_area_size(&self) -> Result<i64>;
        #[doc(alias = "GetSdCardProtectedAreaSize")]
        [4] fn sd_card_protected_area_size(&self) -> Result<i64>;
        /// Returns the errors and the length of the log that was written to `buffer`.
        [5] fn get_and_clear_sd_card_error_info(&self, output: OutBuffer<'_>, size: i64)
            -> Result<(StorageErrorInfo, i64)>;
        #[doc(alias = "GetMmcCid")]
        [100] fn mmc_cid(&self, buffer: OutBuffer<'_>, size: i64) -> Result;
        /// Returns an [`MmcSpeedMode`](ams_fs::MmcSpeedMode).
        #[doc(alias = "GetMmcSpeedMode")]
        [101] fn mmc_speed_mode(&self) -> Result<i64>;
        #[doc(alias = "GetMmcPatrolCount")]
        [112] fn mmc_patrol_count(&self) -> Result<u32>;
        /// Returns the errors and the length of the log that was written to `buffer`.
        [113] fn get_and_clear_mmc_error_info(&self, output: OutBuffer<'_>, size: i64)
            -> Result<(StorageErrorInfo, i64)>;
        #[doc(alias = "GetMmcExtendedCsd")]
        [114] fn mmc_extended_csd(&self, buffer: OutBuffer<'_>, size: i64) -> Result;
        [200] fn is_game_card_inserted(&self) -> Result<bool>;
        #[doc(alias = "GetGameCardHandle")]
        [202] fn game_card_handle(&self) -> Result<GameCardHandle>;
        #[doc(alias = "GetGameCardIdSet")]
        [208] fn game_card_id_set(&self, buffer: OutBuffer<'_>, size: i64) -> Result;
        #[doc(alias = "GetGameCardErrorReportInfo")]
        [217] fn game_card_error_report_info(&self) -> Result<GameCardErrorReportInfo>;
        #[doc(alias = "GetGameCardDeviceId")]
        [218] fn game_card_device_id(&self, buffer: OutBuffer<'_>, size: i64) -> Result;
    }
}

interface! {
    /// Has an event that is signaled when something happens.
    pub trait IEventNotifier(0xA7E3_A62C) => EventNotifierClient {
        #[doc(alias = "GetEventHandle")]
        [0] fn event_handle(&self) -> Result<OutCopyHandle>;
    }
}
