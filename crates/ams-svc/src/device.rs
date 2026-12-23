// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Constants of the board.

use ams_util::KIB;

use crate::types::open_enums;

open_enums! {
    /// A device behind the SMMU.
    pub struct DeviceName(u32) {
        AFI = 0,
        AVPC = 1,
        DC = 2,
        DCB = 3,
        HC = 4,
        HDA = 5,
        ISP2 = 6,
        MSENC_NVENC = 7,
        NV = 8,
        NV2 = 9,
        PPCS = 10,
        SATA = 11,
        VI = 12,
        VIC = 13,
        XUSB_HOST = 14,
        XUSB_DEV = 15,
        TSEC = 16,
        PPCS1 = 17,
        DC1 = 18,
        SDMMC1A = 19,
        SDMMC2A = 20,
        SDMMC3A = 21,
        SDMMC4A = 22,
        ISP2B = 23,
        GPU = 24,
        GPUB = 25,
        PPCS2 = 26,
        NVDEC = 27,
        APE = 28,
        SE = 29,
        NVJPG = 30,
        HC1 = 31,
        SE1 = 32,
        AXIAP = 33,
        ETR = 34,
        TSECB = 35,
        TSEC1 = 36,
        TSECB1 = 37,
        NVDEC1 = 38,
    }

    /// A range of I/O memory that a process can get regions of.
    pub struct IoPoolType(u32) {
        /// The name is not official.
        PCIE_A2 = 0,
    }
}

impl DeviceName {
    pub const COUNT: usize = 39;
}

impl IoPoolType {
    pub const COUNT: usize = 1;
}

/// What the system modules need of the memory that devices can reach.
#[doc(alias = "RequiredNonSecureSystemMemorySize")]
pub mod required_non_secure_system_memory_size {
    use super::KIB;

    pub const VI: usize = 0x2280 * 4 * KIB;
    pub const VI_FATAL: usize = 0x200 * 4 * KIB;
    pub const NVSERVICES: usize = 0x704 * 4 * KIB;
    pub const MISC: usize = 0x80 * 4 * KIB;

    pub const TOTAL: usize = VI + NVSERVICES + MISC;
    #[doc(alias = "RequiredNonSecureSystemMemorySizeWithFatal")]
    pub const TOTAL_WITH_FATAL: usize = TOTAL + VI_FATAL;
}
