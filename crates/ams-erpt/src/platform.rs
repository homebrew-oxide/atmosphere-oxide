// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the server needs from the rest of the system.

use alloc::boxed::Box;
use core::fmt::{self, Write};

use ams_err::{ContextDescriptor, PulledContext};
use ams_fs::{
    FileSystem, FileSystemProxyErrorInfo, GAME_CARD_CID_SIZE, GAME_CARD_DEVICE_ID_SIZE,
    GameCardErrorReportInfo, MMC_CID_SIZE, MMC_EXTENDED_CSD_SIZE, MemoryReportInfo, MmcSpeedMode,
    SD_CARD_CID_SIZE, SaveDataFlags, SdCardSpeedMode, StorageErrorInfo,
};
use ams_results::{Error, Result};
use ams_settings::{FirmwareVersion, ProductModel, Settings, SystemRegionCode, SystemSettings};
use ams_svc::LimitableResource;
use ams_time::{PosixTime, SteadyClockTimePoint};
use ams_util::{KIB, MIB, TimeSpan, Uuid};

use crate::{DEFAULT_DATA_SIZE, NotifiableErrorCodesData};

/// How to create the save data of the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SaveDataSettings {
    pub id: u64,
    pub size: i64,
    pub journal_size: i64,
    pub flags: SaveDataFlags,
}

/// The save data of the server.
pub const SAVE_DATA: SaveDataSettings = SaveDataSettings {
    id: 0x8000_0000_0000_00D1,
    size: 11 * MIB as i64,
    journal_size: 2720 * KIB as i64,
    // It stays when the user deletes all settings but no save data.
    flags: SaveDataFlags::KEEP_AFTER_RESETTING_SYSTEM_SAVE_DATA_WITHOUT_USER_SAVE_DATA,
};

/// The last messages of a storage driver.
#[derive(Clone, Copy, Debug)]
pub struct ErrorLog {
    pub text: [u8; DEFAULT_DATA_SIZE],
    pub size: usize,
}

impl Default for ErrorLog {
    fn default() -> Self {
        Self {
            text: [0; DEFAULT_DATA_SIZE],
            size: 0,
        }
    }
}

impl ErrorLog {
    pub(crate) fn as_bytes(&self) -> &[u8] {
        &self.text[..self.size.min(self.text.len())]
    }
}

/// The files of the server and what the file system server knows about the storages.
pub trait Storages: Send + Sync {
    /// Opens the save data of the server, see [`SAVE_DATA`].
    ///
    /// This has to create the save data if there is none, and make it larger if it is too small.
    #[doc(alias = "MountSystemSaveData")]
    fn open_save_data(&self) -> Result<Box<dyn FileSystem>>;
    /// Deletes the save data. Nothing uses it any more.
    #[doc(alias = "DeleteSystemSaveData")]
    fn delete_save_data(&self) -> Result;
    /// Opens the directory for reports on the SD card.
    #[doc(alias = "MountSdCardErrorReportDirectoryForAtmosphere")]
    fn open_report_directory(&self) -> Result<Box<dyn FileSystem>>;

    #[doc(alias = "GetMmcCid")]
    fn mmc_cid(&self) -> Result<[u8; MMC_CID_SIZE]>;
    #[doc(alias = "GetMmcSpeedMode")]
    fn mmc_speed_mode(&self) -> Result<MmcSpeedMode>;
    #[doc(alias = "GetMmcExtendedCsd")]
    fn mmc_extended_csd(&self) -> Result<[u8; MMC_EXTENDED_CSD_SIZE]>;
    #[doc(alias = "GetMmcPatrolCount")]
    fn mmc_patrol_count(&self) -> Result<u32>;
    /// Returns the errors since the last call.
    #[doc(alias = "GetAndClearMmcErrorInfo")]
    fn take_mmc_error_info(&self) -> Result<(StorageErrorInfo, ErrorLog)>;

    #[doc(alias = "GetSdCardCid")]
    fn sd_card_cid(&self) -> Result<[u8; SD_CARD_CID_SIZE]>;
    #[doc(alias = "GetSdCardSpeedMode")]
    fn sd_card_speed_mode(&self) -> Result<SdCardSpeedMode>;
    #[doc(alias = "GetSdCardUserAreaSize")]
    fn sd_card_user_area_size(&self) -> Result<i64>;
    #[doc(alias = "GetSdCardProtectedAreaSize")]
    fn sd_card_protected_area_size(&self) -> Result<i64>;
    /// Returns the errors since the last call.
    #[doc(alias = "GetAndClearSdCardErrorInfo")]
    fn take_sd_card_error_info(&self) -> Result<(StorageErrorInfo, ErrorLog)>;

    #[doc(alias = "IsGameCardInserted")]
    fn is_game_card_inserted(&self) -> bool;
    #[doc(alias = "GetGameCardCid")]
    fn game_card_cid(&self) -> Result<[u8; GAME_CARD_CID_SIZE]>;
    #[doc(alias = "GetGameCardDeviceId")]
    fn game_card_device_id(&self) -> Result<[u8; GAME_CARD_DEVICE_ID_SIZE]>;
    #[doc(alias = "GetGameCardErrorReportInfo")]
    fn game_card_error_report_info(&self) -> Result<GameCardErrorReportInfo>;

    /// Returns the errors since the last call.
    #[doc(alias = "GetAndClearFileSystemProxyErrorInfo")]
    fn take_file_system_proxy_error_info(&self) -> Result<FileSystemProxyErrorInfo>;
    /// Returns the use of memory since the last call.
    #[doc(alias = "GetAndClearMemoryReportInfo")]
    fn take_memory_report_info(&self) -> Result<MemoryReportInfo>;
}

/// What the server needs from the rest of the system.
pub trait Platform: Send + Sync {
    fn storages(&self) -> &dyn Storages;

    /// Returns the time that the user has set.
    fn user_time(&self) -> Result<PosixTime>;
    fn network_time(&self) -> Result<PosixTime>;
    fn steady_time_point(&self) -> Result<SteadyClockTimePoint>;
    fn steady_clock_internal_offset(&self) -> Result<TimeSpan>;

    /// Fills a buffer for keys.
    #[doc(alias = "GenerateCryptographicallyRandomBytes")]
    fn fill_random(&self, buffer: &mut [u8]);

    fn new_uuid(&self) -> Uuid {
        ams_os::random_uuid()
    }

    /// Asks for the details of an error. This exists since 11.0.0.
    #[doc(alias = "PullErrorContext")]
    fn error_context(
        &self,
        descriptor: ContextDescriptor,
        error: Error,
        buffer: &mut [u8],
    ) -> Result<PulledContext>;

    /// Returns the limit and the highest use of a resource for the system.
    fn resource_use(&self, resource: LimitableResource) -> Result<(i64, i64)>;
}

/// The versions and the model of the console, with zeros after the texts.
#[derive(Clone, Copy, Debug)]
pub struct SystemInfo {
    #[doc(alias = "os_version")]
    pub(crate) display_version: [u8; 0x18],
    pub(crate) private_os_version: [u8; 96],
    pub(crate) product_model: [u8; 16],
    pub(crate) region: [u8; 34],
}

impl SystemInfo {
    /// Reads the settings of the system.
    #[doc(alias = "GetSystemInfo")]
    pub fn read(settings: &Settings, system_settings: &SystemSettings) -> Result<Self> {
        Ok(Self::new(
            &system_settings.firmware_version()?,
            system_settings.product_model()?,
            settings.region_code()?,
        ))
    }

    pub fn new(version: &FirmwareVersion, model: ProductModel, region: SystemRegionCode) -> Self {
        let mut info = Self {
            display_version: [0; 0x18],
            private_os_version: [0; 96],
            product_model: [0; 16],
            region: [0; 34],
        };
        copy_text(&mut info.display_version, &version.display_version);

        let revision = until_zero(&version.version_hash);
        let revision = &revision[..revision.len().min(8)];
        let parts = [until_zero(&version.display_title), b" (", revision, b")"].concat();
        copy_text(&mut info.private_os_version, &parts);

        // Both texts are short enough for their arrays.
        let mut text = TextWriter::new(&mut info.product_model);
        let _ = match model {
            ProductModel::INVALID => text.write_str("Invalid"),
            ProductModel::NX => text.write_str("NX"),
            ProductModel(number) => write!(text, "{number}"),
        };
        let region = match region.0 {
            0 => "Japan",
            1 => "Usa",
            2 => "Europe",
            3 => "Australia",
            4 => "HongKongTaiwanKorea",
            5 => "China",
            _ => "RegionUnknown",
        };
        copy_text(&mut info.region, region.as_bytes());
        info
    }

    #[doc(alias = "PopNotifiableErrorCodes")]
    pub(crate) fn describe(&self, data: &mut NotifiableErrorCodesData) {
        data.firmware_display_version = self.display_version;
        data.private_os_version = self.private_os_version;
        data.product_model = self.product_model;
        data.region_code = self.region;
    }
}

/// Returns the bytes in front of the first zero.
pub(crate) fn until_zero(text: &[u8]) -> &[u8] {
    let length = text.iter().position(|&byte| byte == 0);
    &text[..length.unwrap_or(text.len())]
}

/// Copies a text up to its first zero, and leaves room for a zero.
pub(crate) fn copy_text(target: &mut [u8], text: &[u8]) {
    let text = until_zero(text);
    let length = text.len().min(target.len() - 1);
    target.fill(0);
    target[..length].copy_from_slice(&text[..length]);
}

/// Writes text into a buffer of zeros, and leaves a zero at the end.
pub(crate) struct TextWriter<'a>(&'a mut [u8]);

impl<'a> TextWriter<'a> {
    pub fn new(buffer: &'a mut [u8]) -> Self {
        Self(buffer)
    }
}

impl Write for TextWriter<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        if text.len() >= self.0.len() {
            return Err(fmt::Error);
        }
        let (target, rest) = core::mem::take(&mut self.0).split_at_mut(text.len());
        target.copy_from_slice(text.as_bytes());
        self.0 = rest;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use bytemuck::Zeroable;

    use super::*;

    #[test]
    fn describes_the_console() {
        let mut version = FirmwareVersion::zeroed();
        version.display_version[..11].copy_from_slice(b"17.0.1\0junk");
        version.display_title[..14].copy_from_slice(b"NintendoSDK 17");
        version.version_hash = [b'a'; 0x40];
        let info = SystemInfo::new(&version, ProductModel::NX, SystemRegionCode(2));
        assert_eq!(until_zero(&info.display_version), b"17.0.1");
        assert_eq!(
            until_zero(&info.private_os_version),
            b"NintendoSDK 17 (aaaaaaaa)"
        );
        assert_eq!(until_zero(&info.product_model), b"NX");
        assert_eq!(until_zero(&info.region), b"Europe");

        version.display_version = [b'1'; 0x18];
        version.display_title = [b'n'; 0x80];
        let info = SystemInfo::new(&version, ProductModel(i32::MIN), SystemRegionCode(77));
        assert_eq!(until_zero(&info.display_version), [b'1'; 0x17]);
        assert_eq!(until_zero(&info.private_os_version), [b'n'; 95]);
        assert_eq!(until_zero(&info.product_model), b"-2147483648");
        assert_eq!(until_zero(&info.region), b"RegionUnknown");
    }
}
