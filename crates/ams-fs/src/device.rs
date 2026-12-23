// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The devices of the console with files on them.

use ams_ncm_types::open_enums;
use ams_sf::values;
use bytemuck::{Pod, Zeroable};

open_enums! {
    /// A partition of the built-in storage.
    pub struct BisPartitionId(u32) {
        /// The hardware partition with BOOT0.
        BOOT_PARTITION_1_ROOT = 0,
        /// The hardware partition with BOOT1.
        BOOT_PARTITION_2_ROOT = 10,
        /// The hardware partition with everything else.
        USER_DATA_ROOT = 20,
        BOOT_CONFIG_AND_PACKAGE_2_PART_1 = 21,
        BOOT_CONFIG_AND_PACKAGE_2_PART_2 = 22,
        BOOT_CONFIG_AND_PACKAGE_2_PART_3 = 23,
        BOOT_CONFIG_AND_PACKAGE_2_PART_4 = 24,
        BOOT_CONFIG_AND_PACKAGE_2_PART_5 = 25,
        BOOT_CONFIG_AND_PACKAGE_2_PART_6 = 26,
        CALIBRATION_BINARY = 27,
        CALIBRATION_FILE = 28,
        SAFE_MODE = 29,
        USER = 30,
        SYSTEM = 31,
        SYSTEM_PROPER_ENCRYPTION = 32,
        SYSTEM_PROPER_PARTITION = 33,
        SIGNED_SYSTEM_PARTITION_ON_SAFE_MODE = 34,
        DEVICE_TREE_BLOB = 35,
        SYSTEM_0 = 36,
    }

    /// A hardware partition of the built-in storage.
    pub struct MmcPartition(u32) {
        USER_DATA = 0,
        BOOT_PARTITION_1 = 1,
        BOOT_PARTITION_2 = 2,
    }

    pub struct MmcSpeedMode(u32) {
        IDENTIFICATION = 0,
        LEGACY_SPEED = 1,
        HIGH_SPEED = 2,
        HS200 = 3,
        HS400 = 4,
        UNKNOWN = 5,
    }

    pub struct SdCardSpeedMode(u32) {
        IDENTIFICATION = 0,
        DEFAULT_SPEED = 1,
        HIGH_SPEED = 2,
        SDR12 = 3,
        SDR25 = 4,
        SDR50 = 5,
        SDR104 = 6,
        DDR50 = 7,
        UNKNOWN = 8,
    }

    /// A file system on a game card.
    pub struct GameCardPartition(u32) {
        UPDATE = 0,
        NORMAL = 1,
        SECURE = 2,
        LOGO = 3,
    }

    /// A range of the bytes on a game card.
    pub struct GameCardPartitionRaw(u32) {
        NORMAL_READABLE = 0,
        SECURE_READABLE = 1,
        ROOT_WRITEABLE = 2,
    }

    pub struct GameCardCompatibilityType(u8) {
        NORMAL = 0,
        TERRA = 1,
    }

    /// Where screenshots and videos are.
    pub struct ImageDirectoryId(u32) {
        NAND = 0,
        SD_CARD = 1,
    }

    /// Slows accesses down to find problems.
    pub struct SpeedEmulationMode(u32) {
        NONE = 0,
        FASTER = 1,
        SLOWER = 2,
        RANDOM = 3,
    }
}

bitflags::bitflags! {
    #[doc(alias = "GameCardAttribute")]
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
    #[repr(transparent)]
    pub struct GameCardAttributes: u8 {
        const AUTO_BOOT = 1 << 0;
        const HISTORY_ERASE = 1 << 1;
        const REPAIR_TOOL = 1 << 2;
        const DIFFERENT_REGION_CUP_TO_TERRA_DEVICE = 1 << 3;
        const DIFFERENT_REGION_CUP_TO_GLOBAL_DEVICE = 1 << 4;
        const HAS_CA10_CERTIFICATE = 1 << 7;
        const _ = !0;
    }
}

/// Stands for the game card until it is taken out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
#[repr(transparent)]
pub struct GameCardHandle(pub u32);

#[doc(alias = "GameCardCidSize")]
pub const GAME_CARD_CID_SIZE: usize = 0x10;
#[doc(alias = "GameCardDeviceIdSize")]
pub const GAME_CARD_DEVICE_ID_SIZE: usize = 0x10;

#[doc(alias = "MmcCidSize")]
pub const MMC_CID_SIZE: usize = 0x10;
#[doc(alias = "MmcExtendedCsdSize")]
pub const MMC_EXTENDED_CSD_SIZE: usize = 0x200;
#[doc(alias = "MmcExtendedCsdOffsetReEolInfo")]
pub const MMC_EXTENDED_CSD_OFFSET_PRE_EOL_INFO: usize = 267;
#[doc(alias = "MmcExtendedCsdOffsetDeviceLifeTimeEstTypA")]
pub const MMC_EXTENDED_CSD_OFFSET_DEVICE_LIFE_TIME_ESTIMATE_TYPE_A: usize = 268;
#[doc(alias = "MmcExtendedCsdOffsetDeviceLifeTimeEstTypB")]
pub const MMC_EXTENDED_CSD_OFFSET_DEVICE_LIFE_TIME_ESTIMATE_TYPE_B: usize = 269;

#[doc(alias = "SdCardCidSize")]
pub const SD_CARD_CID_SIZE: usize = 0x10;

/// Removes the serial number from the ID of the built-in storage.
#[doc(alias = "ClearMmcCidSerialNumber")]
pub fn clear_mmc_cid_serial_number(cid: &mut [u8; MMC_CID_SIZE]) {
    cid[1..5].fill(0);
}

/// Removes the serial number from the ID of an SD card.
#[doc(alias = "ClearSdCardCidSerialNumber")]
pub fn clear_sd_card_cid_serial_number(cid: &mut [u8; SD_CARD_CID_SIZE]) {
    cid[2..6].fill(0);
}

/// What makes the keys of the contents on an SD card different for every console.
#[derive(Clone, Copy, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(transparent)]
pub struct EncryptionSeed(pub [u8; 0x10]);

/// Hides the seed.
impl core::fmt::Debug for EncryptionSeed {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("EncryptionSeed(..)")
    }
}

/// What went wrong with game cards since the console started.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct GameCardErrorReportInfo {
    pub game_card_crc_error_num: u16,
    pub last_deactivate_reason: u8,
    reserved1: u8,
    pub asic_crc_error_num: u16,
    reserved2: u16,
    pub refresh_num: u16,
    reserved3: u16,
    pub retry_limit_out_num: u16,
    pub timeout_retry_num: u16,
    pub asic_reinitialize_failure_detail: u16,
    pub insertion_count: u16,
    pub removal_count: u16,
    pub asic_reinitialize_num: u16,
    pub initialize_count: u32,
    pub asic_reinitialize_failure_num: u16,
    pub awaken_failure_num: u16,
    reserved4: u16,
    pub refresh_succeeded_count: u16,
    pub last_read_error_page_address: u32,
    pub last_read_error_page_count: u32,
    pub awaken_count: u32,
    pub read_count_from_insert: u32,
    pub read_count_from_awaken: u32,
    pub last_deactivate_reason_result: u32,
    reserved5: u32,
}

const _: () = assert!(size_of::<GameCardErrorReportInfo>() == 0x40);

values!(
    GameCardAttributes,
    GameCardHandle,
    EncryptionSeed,
    GameCardErrorReportInfo
);
