// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Registers inside of the devices.

use ams_results::{Result, sdmmc};
use bitflags::bitflags;

use crate::{DEVICE_CSD_SIZE, SECTOR_SIZE, SpeedMode};

pub const MMC_EXTENDED_CSD_SIZE: usize = 0x200;
pub const SD_CARD_SCR_SIZE: usize = 0x08;
pub const SD_CARD_SWITCH_FUNCTION_STATUS_SIZE: usize = 0x40;
#[doc(alias = "SdCardSdStatusSize")]
pub const SD_CARD_SD_STATUS_SIZE: usize = 0x40;

bitflags! {
    /// The answer to most commands.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct DeviceStatus: u32 {
        const AKE_SEQ_ERROR = 1 << 3;
        const APP_CMD = 1 << 5;
        const SWITCH_ERROR = 1 << 7;
        const CURRENT_STATE = 0b1111 << 9;
        const ERASE_RESET = 1 << 13;
        const WP_ERASE_SKIP = 1 << 15;
        const CID_CSD_OVERWRITE = 1 << 16;
        const ERROR = 1 << 19;
        const CC_ERROR = 1 << 20;
        const DEVICE_ECC_FAILED = 1 << 21;
        const ILLEGAL_COMMAND = 1 << 22;
        const COM_CRC_ERROR = 1 << 23;
        const LOCK_UNLOCK_FAILED = 1 << 24;
        const WP_VIOLATION = 1 << 26;
        const ERASE_PARAM = 1 << 27;
        const ERASE_SEQ_ERROR = 1 << 28;
        const BLOCK_LEN_ERROR = 1 << 29;
        const ADDRESS_MISALIGNED = 1 << 30;
        const ADDRESS_OUT_OF_RANGE = 1 << 31;

        // The other bits have a meaning only for some devices.
        const _ = !0;
    }
}

impl DeviceStatus {
    #[doc(alias = "DeviceStatus_ErrorMask")]
    pub const ALL_ERRORS: Self = Self::SWITCH_ERROR
        .union(Self::ERASE_RESET)
        .union(Self::WP_ERASE_SKIP)
        .union(Self::CID_CSD_OVERWRITE)
        .union(Self::ERROR)
        .union(Self::CC_ERROR)
        .union(Self::DEVICE_ECC_FAILED)
        .union(Self::ILLEGAL_COMMAND)
        .union(Self::COM_CRC_ERROR)
        .union(Self::LOCK_UNLOCK_FAILED)
        .union(Self::WP_VIOLATION)
        .union(Self::ERASE_PARAM)
        .union(Self::ERASE_SEQ_ERROR)
        .union(Self::BLOCK_LEN_ERROR)
        .union(Self::ADDRESS_MISALIGNED)
        .union(Self::ADDRESS_OUT_OF_RANGE);

    #[doc(alias = "GetDeviceState")]
    pub const fn state(self) -> DeviceState {
        use DeviceState::*;

        const STATES: [DeviceState; 16] = [
            Idle, Ready, Ident, Stby, Tran, Data, Rcv, Prg, Dis, Rsvd0, Rsvd1, Rsvd2, Rsvd3, Rsvd4,
            Rsvd5, RsvdIoMode,
        ];
        STATES[(self.bits() >> 9 & 0b1111) as usize]
    }

    /// Returns the most important error.
    ///
    /// [`Self::SWITCH_ERROR`] counts only for eMMC.
    #[doc(alias = "CheckDeviceStatus")]
    pub fn check(self, is_mmc: bool) -> Result {
        let errors = [
            (Self::COM_CRC_ERROR, sdmmc::DEVICE_STATUS_COM_CRC_ERROR),
            (
                Self::DEVICE_ECC_FAILED,
                sdmmc::DEVICE_STATUS_DEVICE_ECC_FAILED,
            ),
            (Self::CC_ERROR, sdmmc::DEVICE_STATUS_CC_ERROR),
            (Self::ERROR, sdmmc::DEVICE_STATUS_ERROR),
            (Self::SWITCH_ERROR, sdmmc::DEVICE_STATUS_SWITCH_ERROR),
            (
                Self::ADDRESS_MISALIGNED,
                sdmmc::DEVICE_STATUS_ADDRESS_MISALIGNED,
            ),
            (Self::BLOCK_LEN_ERROR, sdmmc::DEVICE_STATUS_BLOCK_LEN_ERROR),
            (Self::ERASE_SEQ_ERROR, sdmmc::DEVICE_STATUS_ERASE_SEQ_ERROR),
            (Self::ERASE_PARAM, sdmmc::DEVICE_STATUS_ERASE_PARAM),
            (Self::WP_VIOLATION, sdmmc::DEVICE_STATUS_WP_VIOLATION),
            (
                Self::LOCK_UNLOCK_FAILED,
                sdmmc::DEVICE_STATUS_LOCK_UNLOCK_FAILED,
            ),
            (
                Self::CID_CSD_OVERWRITE,
                sdmmc::DEVICE_STATUS_CID_CSD_OVERWRITE,
            ),
            (Self::WP_ERASE_SKIP, sdmmc::DEVICE_STATUS_WP_ERASE_SKIP),
            (Self::ERASE_RESET, sdmmc::DEVICE_STATUS_ERASE_RESET),
            (Self::ILLEGAL_COMMAND, sdmmc::DEVICE_STATUS_ILLEGAL_COMMAND),
            (
                Self::ADDRESS_OUT_OF_RANGE,
                sdmmc::DEVICE_STATUS_ADDRESS_OUT_OF_RANGE,
            ),
        ];

        let status = if is_mmc {
            self
        } else {
            self - Self::SWITCH_ERROR
        };
        match errors.into_iter().find(|(flag, _)| status.contains(*flag)) {
            Some((_, error)) => Err(error),
            None => Ok(()),
        }
    }
}

/// What the device does at the moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceState {
    Idle = 0,
    Ready = 1,
    Ident = 2,
    Stby = 3,
    Tran = 4,
    Data = 5,
    Rcv = 6,
    Prg = 7,
    Dis = 8,
    Rsvd0 = 9,
    Rsvd1 = 10,
    Rsvd2 = 11,
    Rsvd3 = 12,
    Rsvd4 = 13,
    Rsvd5 = 14,
    RsvdIoMode = 15,
}

/// The device specific data, least significant byte first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Csd(pub [u8; DEVICE_CSD_SIZE]);

impl Csd {
    const fn word(&self, index: usize) -> u32 {
        u16::from_le_bytes([self.0[2 * index], self.0[2 * index + 1]]) as u32
    }

    /// Returns the binary logarithm of the sectors per capacity unit of old
    /// devices.
    #[doc(alias = "GetLegacyCapacityParameters")]
    fn legacy_unit_shift(&self) -> Result<u32> {
        let size_multiplier = self.word(2) >> 7 & 0x7;
        let block_length = self.word(4) >> 8 & 0xF;
        (block_length + size_multiplier + 2)
            .checked_sub(SECTOR_SIZE.ilog2())
            .ok_or(sdmmc::UNEXPECTED_DEVICE_CSD_VALUE)
    }

    /// Returns the number of sectors of devices with up to 2 GB.
    #[doc(alias = "SetLegacyMemoryCapacity")]
    pub fn legacy_capacity(&self) -> Result<u32> {
        let size = self.word(3) >> 6 & 0x3FF | (self.word(4) & 0x3) << 10;
        Ok((size + 1) << self.legacy_unit_shift()?)
    }

    /// Returns whether an eMMC is older than version 4 of its standard, which
    /// added the extended CSD.
    #[doc(alias = "IsLessThanSpecification4")]
    pub const fn is_mmc_before_version_4(&self) -> bool {
        self.0[14] >> 2 & 0xF < 4
    }

    /// Returns whether an SD card uses the old layout of this register.
    #[doc(alias = "IsLessThanCsdVersion2")]
    pub const fn is_sd_version_1(&self) -> bool {
        self.0[14] >> 6 == 0
    }

    /// Returns the number of sectors of an SD card.
    #[doc(alias = "GetMemoryCapacityFromCsd")]
    pub fn sd_capacity(&self) -> Result<u32> {
        if self.is_sd_version_1() {
            return self.legacy_capacity();
        }
        let size = (self.word(3) & 0x3FFF) << 8 | self.word(2) >> 8;
        Ok((size + 1) << 10)
    }
}

/// The extended CSD of an eMMC.
#[derive(Clone, Copy, Debug)]
pub struct ExtendedCsd<'a>(pub &'a [u8; MMC_EXTENDED_CSD_SIZE]);

impl ExtendedCsd<'_> {
    #[doc(alias = "IsBkopAutoEnable")]
    pub const fn has_automatic_background_operations(&self) -> bool {
        self.0[163] & 1 << 1 != 0
    }

    pub const fn device_type(&self) -> MmcDeviceType {
        MmcDeviceType::from_bits_retain(self.0[196])
    }

    /// Returns the number of sectors of the user data partition.
    #[doc(alias = "GetMemoryCapacityFromExtCsd")]
    pub const fn capacity(&self) -> u32 {
        u32::from_le_bytes([self.0[212], self.0[213], self.0[214], self.0[215]])
    }

    /// Returns the number of sectors of each boot partition.
    #[doc(alias = "GetBootPartitionMemoryCapacityFromExtCsd")]
    pub const fn boot_partition_capacity(&self) -> u32 {
        self.0[226] as u32 * (128 * 1024 / SECTOR_SIZE as u32)
    }

    #[doc(alias = "GetCurrentSpeedModeFromExtCsd")]
    pub const fn speed_mode(&self) -> Result<SpeedMode> {
        match self.0[185] & 0xF {
            0 => Ok(SpeedMode::MmcLegacySpeed),
            1 => Ok(SpeedMode::MmcHighSpeed),
            2 => Ok(SpeedMode::MmcHs200),
            3 => Ok(SpeedMode::MmcHs400),
            _ => Err(sdmmc::UNEXPECTED_MMC_EXTENDED_CSD_VALUE),
        }
    }
}

bitflags! {
    /// The speed modes that an eMMC supports.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    #[doc(alias = "DeviceType")]
    pub struct MmcDeviceType: u8 {
        #[doc(alias = "DeviceType_HighSpeed26MHz")]
        const HIGH_SPEED_26_MHZ = 1 << 0;
        #[doc(alias = "DeviceType_HighSpeed52MHz")]
        const HIGH_SPEED_52_MHZ = 1 << 1;
        #[doc(alias = "DeviceType_HighSpeedDdr52MHz1_8VOr3_0V")]
        const HIGH_SPEED_DDR_52_MHZ_1_8_V_OR_3_0_V = 1 << 2;
        #[doc(alias = "DeviceType_HighSpeedDdr52MHz1_2V")]
        const HIGH_SPEED_DDR_52_MHZ_1_2_V = 1 << 3;
        #[doc(alias = "DeviceType_Hs200Sdr200MHz1_8V")]
        const HS200_SDR_200_MHZ_1_8_V = 1 << 4;
        #[doc(alias = "DeviceType_Hs200Sdr200MHz1_2V")]
        const HS200_SDR_200_MHZ_1_2_V = 1 << 5;
        #[doc(alias = "DeviceType_Hs400Sdr200MHz1_8V")]
        const HS400_SDR_200_MHZ_1_8_V = 1 << 6;
        #[doc(alias = "DeviceType_Hs400Sdr200MHz1_2V")]
        const HS400_SDR_200_MHZ_1_2_V = 1 << 7;
    }
}

/// The configuration register of an SD card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scr(pub [u8; SD_CARD_SCR_SIZE]);

impl Scr {
    /// Returns whether the card is older than version 1.1 of its standard,
    /// which added the switch command.
    #[doc(alias = "IsLessThanSpecification1_1")]
    pub const fn is_before_version_1_1(&self) -> bool {
        self.0[0] & 0xF < 1
    }

    #[doc(alias = "GetSdBusWidths")]
    #[doc(alias = "IsSupportedBusWidth4Bit")]
    pub const fn supports_four_bit_bus(&self) -> bool {
        self.0[1] & 0x4 != 0
    }
}

/// The access modes of the switch command of SD cards.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "SwitchFunctionAccessMode")]
pub enum AccessMode {
    Default = 0,
    HighSpeed = 1,
    Sdr50 = 2,
    Sdr104 = 3,
    Ddr50 = 4,
}

/// The answer of an SD card to the switch command.
#[derive(Clone, Copy, Debug)]
pub struct SwitchFunctionStatus<'a>(pub &'a [u8; SD_CARD_SWITCH_FUNCTION_STATUS_SIZE]);

impl SwitchFunctionStatus<'_> {
    /// Returns the current that the card needs in milliamperes.
    #[doc(alias = "GetMaximumCurrentConsumption")]
    pub const fn max_current(&self) -> u16 {
        u16::from_be_bytes([self.0[0], self.0[1]])
    }

    #[doc(alias = "IsSupportedAccessMode")]
    pub const fn supports(&self, mode: AccessMode) -> bool {
        self.0[13] & 1 << mode as u8 != 0
    }

    /// Returns whether the card selected the mode.
    #[doc(alias = "IsAccessModeInFunctionSelection")]
    pub const fn has_selected(&self, mode: AccessMode) -> bool {
        self.0[16] & 0xF == mode as u8
    }

    #[doc(alias = "GetCurrentSpeedMode")]
    pub const fn speed_mode(&self, is_uhs_i: bool) -> Result<SpeedMode> {
        Ok(match (self.0[16] & 0xF, is_uhs_i) {
            (0, true) => SpeedMode::SdCardSdr12,
            (0, false) => SpeedMode::SdCardDefaultSpeed,
            (1, true) => SpeedMode::SdCardSdr25,
            (1, false) => SpeedMode::SdCardHighSpeed,
            (2, _) => SpeedMode::SdCardSdr50,
            (3, _) => SpeedMode::SdCardSdr104,
            (4, _) => SpeedMode::SdCardDdr50,
            _ => return Err(sdmmc::UNEXPECTED_SD_CARD_SWITCH_FUNCTION_STATUS),
        })
    }
}

/// The extended status of an SD card.
#[derive(Clone, Copy, Debug)]
pub struct SdStatus<'a>(pub &'a [u8; SD_CARD_SD_STATUS_SIZE]);

impl SdStatus<'_> {
    /// Returns the number of sectors that are reserved for copy protection.
    #[doc(alias = "GetSizeOfProtectedArea")]
    #[doc(alias = "GetSdCardProtectedAreaCapacity")]
    pub fn protected_area_capacity(&self, csd: &Csd) -> Result<u32> {
        let size = u32::from_be_bytes([self.0[4], self.0[5], self.0[6], self.0[7]]);
        if csd.is_sd_version_1() {
            Ok(size << csd.legacy_unit_shift()?)
        } else {
            Ok(size / SECTOR_SIZE as u32)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_status() {
        assert_eq!(
            DeviceStatus::from_bits_retain(0x900).state(),
            DeviceState::Tran
        );
        assert_eq!(
            DeviceStatus::from_bits_retain(0x1E00).state(),
            DeviceState::RsvdIoMode
        );
        assert_eq!(DeviceStatus::from_bits_retain(0x928).check(true), Ok(()));
        assert_eq!(DeviceStatus::ALL_ERRORS.bits(), 0xFDF9_A080);

        assert_eq!(
            DeviceStatus::ALL_ERRORS.check(true),
            Err(sdmmc::DEVICE_STATUS_COM_CRC_ERROR)
        );
        assert_eq!(
            DeviceStatus::SWITCH_ERROR.check(true),
            Err(sdmmc::DEVICE_STATUS_SWITCH_ERROR)
        );
        assert_eq!(DeviceStatus::SWITCH_ERROR.check(false), Ok(()));
        assert_eq!(
            (DeviceStatus::SWITCH_ERROR | DeviceStatus::ADDRESS_OUT_OF_RANGE).check(false),
            Err(sdmmc::DEVICE_STATUS_ADDRESS_OUT_OF_RANGE)
        );
        for flag in DeviceStatus::ALL_ERRORS.iter() {
            assert!(flag.check(true).is_err(), "{flag:?}");
        }
    }

    /// Packs bit fields of a CSD. The first number is the lowest bit in the
    /// numbering of the standard, which includes the checksum byte.
    fn csd(fields: &[(u32, u128)]) -> Csd {
        let bits = fields
            .iter()
            .fold(0, |bits, (offset, value)| bits | value << (offset - 8));
        Csd(u128::to_le_bytes(bits))
    }

    #[test]
    fn legacy_capacity() {
        // C_SIZE, C_SIZE_MULT and READ_BL_LEN of a 1 GB card.
        let card = csd(&[(62, 3839), (47, 7), (80, 9)]);
        assert_eq!(card.legacy_capacity(), Ok(3840 * 512));
        assert_eq!(card.sd_capacity(), Ok(3840 * 512));
        // The largest value uses blocks of 2 KiB.
        let card = csd(&[(62, 0xFFF), (47, 7), (80, 11)]);
        assert_eq!(card.legacy_capacity(), Ok(4096 << 11));

        let card = csd(&[(62, 1), (47, 0), (80, 6)]);
        assert_eq!(
            card.legacy_capacity(),
            Err(sdmmc::UNEXPECTED_DEVICE_CSD_VALUE)
        );
    }

    #[test]
    fn sd_capacity() {
        // CSD_STRUCTURE and C_SIZE of a card with 32 GB.
        let card = csd(&[(126, 1), (48, 0xEE7F)]);
        assert!(!card.is_sd_version_1());
        assert_eq!(card.sd_capacity(), Ok(0xEE80 << 10));
    }

    #[test]
    fn mmc_version() {
        assert!(csd(&[(122, 3)]).is_mmc_before_version_4());
        assert!(!csd(&[(122, 4)]).is_mmc_before_version_4());
    }

    #[test]
    fn extended_csd() {
        let mut bytes = [0; 512];
        bytes[163] = 2;
        bytes[185] = 0x13;
        bytes[196] = 0x57;
        bytes[212..216].copy_from_slice(&0x03A3_E000u32.to_le_bytes());
        bytes[226] = 0x20;
        let csd = ExtendedCsd(&bytes);
        assert!(csd.has_automatic_background_operations());
        assert_eq!(csd.speed_mode(), Ok(SpeedMode::MmcHs400));
        assert!(csd.device_type().contains(
            MmcDeviceType::HS400_SDR_200_MHZ_1_8_V | MmcDeviceType::HS200_SDR_200_MHZ_1_8_V
        ));
        assert_eq!(csd.capacity(), 0x03A3_E000);
        assert_eq!(csd.boot_partition_capacity(), 0x2000);

        bytes[185] = 4;
        assert!(ExtendedCsd(&bytes).speed_mode().is_err());
    }

    #[test]
    fn sd_registers() {
        assert!(Scr([0; 8]).is_before_version_1_1());
        let scr = Scr([0x02, 0x35, 0x80, 0, 0, 0, 0, 0]);
        assert!(!scr.is_before_version_1_1());
        assert!(scr.supports_four_bit_bus());

        let mut bytes = [0; 64];
        bytes[..2].copy_from_slice(&[0x01, 0x90]);
        bytes[13] = 0b1010;
        bytes[16] = 3;
        let status = SwitchFunctionStatus(&bytes);
        assert_eq!(status.max_current(), 400);
        assert!(status.supports(AccessMode::Sdr104));
        assert!(!status.supports(AccessMode::Sdr50));
        assert!(status.has_selected(AccessMode::Sdr104));
        assert_eq!(status.speed_mode(true), Ok(SpeedMode::SdCardSdr104));
        bytes[16] = 1;
        let status = SwitchFunctionStatus(&bytes);
        assert_eq!(status.speed_mode(true), Ok(SpeedMode::SdCardSdr25));
        assert_eq!(status.speed_mode(false), Ok(SpeedMode::SdCardHighSpeed));
        bytes[16] = 0xF;
        assert!(SwitchFunctionStatus(&bytes).speed_mode(false).is_err());
    }

    #[test]
    fn protected_area() {
        let mut bytes = [0; 64];
        bytes[4..8].copy_from_slice(&0x0400_0000u32.to_be_bytes());
        let status = SdStatus(&bytes);
        let card = csd(&[(126, 1), (48, 0xEE7F)]);
        assert_eq!(status.protected_area_capacity(&card), Ok(0x20000));

        bytes[4..8].copy_from_slice(&0x28u32.to_be_bytes());
        let card = csd(&[(62, 3839), (47, 7), (80, 9)]);
        assert_eq!(
            SdStatus(&bytes).protected_area_capacity(&card),
            Ok(0x28 << 9)
        );
    }
}
