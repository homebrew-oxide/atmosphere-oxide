// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

/// The voltage of the bus to the device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BusPower {
    Off = 0,
    #[doc(alias = "BusPower_1_8V")]
    V1_8 = 1,
    #[doc(alias = "BusPower_3_3V")]
    V3_3 = 2,
}

/// The number of data lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BusWidth {
    #[doc(alias = "BusWidth_1Bit")]
    Bits1 = 0,
    #[doc(alias = "BusWidth_4Bit")]
    Bits4 = 1,
    #[doc(alias = "BusWidth_8Bit")]
    Bits8 = 2,
}

/// The timing of the bus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpeedMode {
    MmcIdentification = 0,
    MmcLegacySpeed = 1,
    MmcHighSpeed = 2,
    MmcHs200 = 3,
    MmcHs400 = 4,
    SdCardIdentification = 5,
    SdCardDefaultSpeed = 6,
    SdCardHighSpeed = 7,
    SdCardSdr12 = 8,
    SdCardSdr25 = 9,
    SdCardSdr50 = 10,
    SdCardSdr104 = 11,
    SdCardDdr50 = 12,
    GcAsicFpgaSpeed = 13,
    GcAsicSpeed = 14,
}

/// The slots of the console.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Port {
    Mmc0 = 0,
    SdCard0 = 1,
    GcAsic0 = 2,
}

/// The two versions of the Tegra X1. They need different electrical settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "IsSocMariko")]
pub enum Soc {
    Erista,
    Mariko,
}

/// Counts of failures since the last query.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ErrorInfo {
    #[doc(alias = "num_activation_failures")]
    pub activation_failures: u32,
    /// Activations that worked only with slower settings.
    #[doc(alias = "num_activation_error_corrections")]
    pub activation_error_corrections: u32,
    #[doc(alias = "num_read_write_failures")]
    pub read_write_failures: u32,
    /// Transfers that worked only after a restart of the device.
    #[doc(alias = "num_read_write_error_corrections")]
    pub read_write_error_corrections: u32,
}

pub const SECTOR_SIZE: usize = 0x200;

pub const DEVICE_CID_SIZE: usize = 0x10;
pub const DEVICE_CSD_SIZE: usize = 0x10;

/// Every buffer for a transfer must have this alignment.
#[doc(alias = "BufferDeviceVirtualAddressAlignment")]
pub const BUFFER_ALIGNMENT: usize = 8;
