// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) 2019 m4xw <m4x@m4xw.net>
// Copyright (c) 2019 Atmosphere-NX

use ams_common::TargetFirmware;

/// The versions of the file system process.
///
/// Its number is the one of the first system version that has it. Since 2.0.0
/// there is a second variant with support for exFAT.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[doc(alias = "FS_VER")]
#[repr(u32)]
pub enum FsVersion {
    V1_0_0,
    V2_0_0,
    V2_0_0Exfat,
    V2_1_0,
    V2_1_0Exfat,
    V3_0_0,
    V3_0_0Exfat,
    V3_0_1,
    V3_0_1Exfat,
    V4_0_0,
    V4_0_0Exfat,
    V4_1_0,
    V4_1_0Exfat,
    V5_0_0,
    V5_0_0Exfat,
    V5_1_0,
    V5_1_0Exfat,
    V6_0_0,
    V6_0_0Exfat,
    V7_0_0,
    V7_0_0Exfat,
    V8_0_0,
    V8_0_0Exfat,
    V8_1_0,
    V8_1_0Exfat,
    V9_0_0,
    V9_0_0Exfat,
    V9_1_0,
    V9_1_0Exfat,
    V10_0_0,
    V10_0_0Exfat,
    V10_2_0,
    V10_2_0Exfat,
    V11_0_0,
    V11_0_0Exfat,
    V12_0_0,
    V12_0_0Exfat,
    V12_0_3,
    V12_0_3Exfat,
    V13_0_0,
    V13_0_0Exfat,
    V13_1_0,
    V13_1_0Exfat,
    V14_0_0,
    V14_0_0Exfat,
    V15_0_0,
    V15_0_0Exfat,
    V16_0_0,
    V16_0_0Exfat,
    V16_0_3,
    V16_0_3Exfat,
    V17_0_0,
    V17_0_0Exfat,
    V18_0_0,
    V18_0_0Exfat,
    V18_1_0,
    V18_1_0Exfat,
    V19_0_0,
    V19_0_0Exfat,
    V20_0_0,
    V20_0_0Exfat,
    V20_1_0,
    V20_1_0Exfat,
    V21_0_0,
    V21_0_0Exfat,
    V21_2_0,
    V21_2_0Exfat,
    V22_0_0,
    V22_0_0Exfat,
    V22_5_0,
    V22_5_0Exfat,
    V23_0_0,
    V23_0_0Exfat,
    V23_5_0,
    V23_5_0Exfat,
    V23_6_0,
    V23_6_0Exfat,
}

impl FsVersion {
    /// Every version in the order of the numbers that the boot loader uses.
    pub const ALL: [Self; 77] = [
        Self::V1_0_0,
        Self::V2_0_0,
        Self::V2_0_0Exfat,
        Self::V2_1_0,
        Self::V2_1_0Exfat,
        Self::V3_0_0,
        Self::V3_0_0Exfat,
        Self::V3_0_1,
        Self::V3_0_1Exfat,
        Self::V4_0_0,
        Self::V4_0_0Exfat,
        Self::V4_1_0,
        Self::V4_1_0Exfat,
        Self::V5_0_0,
        Self::V5_0_0Exfat,
        Self::V5_1_0,
        Self::V5_1_0Exfat,
        Self::V6_0_0,
        Self::V6_0_0Exfat,
        Self::V7_0_0,
        Self::V7_0_0Exfat,
        Self::V8_0_0,
        Self::V8_0_0Exfat,
        Self::V8_1_0,
        Self::V8_1_0Exfat,
        Self::V9_0_0,
        Self::V9_0_0Exfat,
        Self::V9_1_0,
        Self::V9_1_0Exfat,
        Self::V10_0_0,
        Self::V10_0_0Exfat,
        Self::V10_2_0,
        Self::V10_2_0Exfat,
        Self::V11_0_0,
        Self::V11_0_0Exfat,
        Self::V12_0_0,
        Self::V12_0_0Exfat,
        Self::V12_0_3,
        Self::V12_0_3Exfat,
        Self::V13_0_0,
        Self::V13_0_0Exfat,
        Self::V13_1_0,
        Self::V13_1_0Exfat,
        Self::V14_0_0,
        Self::V14_0_0Exfat,
        Self::V15_0_0,
        Self::V15_0_0Exfat,
        Self::V16_0_0,
        Self::V16_0_0Exfat,
        Self::V16_0_3,
        Self::V16_0_3Exfat,
        Self::V17_0_0,
        Self::V17_0_0Exfat,
        Self::V18_0_0,
        Self::V18_0_0Exfat,
        Self::V18_1_0,
        Self::V18_1_0Exfat,
        Self::V19_0_0,
        Self::V19_0_0Exfat,
        Self::V20_0_0,
        Self::V20_0_0Exfat,
        Self::V20_1_0,
        Self::V20_1_0Exfat,
        Self::V21_0_0,
        Self::V21_0_0Exfat,
        Self::V21_2_0,
        Self::V21_2_0Exfat,
        Self::V22_0_0,
        Self::V22_0_0Exfat,
        Self::V22_5_0,
        Self::V22_5_0Exfat,
        Self::V23_0_0,
        Self::V23_0_0Exfat,
        Self::V23_5_0,
        Self::V23_5_0Exfat,
        Self::V23_6_0,
        Self::V23_6_0Exfat,
    ];

    pub fn from_raw(raw: u32) -> Option<Self> {
        Self::ALL.get(usize::try_from(raw).ok()?).copied()
    }

    /// Returns the first system version that has this version.
    pub const fn firmware(self) -> TargetFirmware {
        match self {
            Self::V1_0_0 => TargetFirmware::V1_0_0,
            Self::V2_0_0 | Self::V2_0_0Exfat => TargetFirmware::V2_0_0,
            Self::V2_1_0 | Self::V2_1_0Exfat => TargetFirmware::V2_1_0,
            Self::V3_0_0 | Self::V3_0_0Exfat => TargetFirmware::V3_0_0,
            Self::V3_0_1 | Self::V3_0_1Exfat => TargetFirmware::V3_0_1,
            Self::V4_0_0 | Self::V4_0_0Exfat => TargetFirmware::V4_0_0,
            Self::V4_1_0 | Self::V4_1_0Exfat => TargetFirmware::V4_1_0,
            Self::V5_0_0 | Self::V5_0_0Exfat => TargetFirmware::V5_0_0,
            Self::V5_1_0 | Self::V5_1_0Exfat => TargetFirmware::V5_1_0,
            Self::V6_0_0 | Self::V6_0_0Exfat => TargetFirmware::V6_0_0,
            Self::V7_0_0 | Self::V7_0_0Exfat => TargetFirmware::V7_0_0,
            Self::V8_0_0 | Self::V8_0_0Exfat => TargetFirmware::V8_0_0,
            Self::V8_1_0 | Self::V8_1_0Exfat => TargetFirmware::V8_1_0,
            Self::V9_0_0 | Self::V9_0_0Exfat => TargetFirmware::V9_0_0,
            Self::V9_1_0 | Self::V9_1_0Exfat => TargetFirmware::V9_1_0,
            Self::V10_0_0 | Self::V10_0_0Exfat => TargetFirmware::V10_0_0,
            Self::V10_2_0 | Self::V10_2_0Exfat => TargetFirmware::V10_2_0,
            Self::V11_0_0 | Self::V11_0_0Exfat => TargetFirmware::V11_0_0,
            Self::V12_0_0 | Self::V12_0_0Exfat => TargetFirmware::V12_0_0,
            Self::V12_0_3 | Self::V12_0_3Exfat => TargetFirmware::V12_0_3,
            Self::V13_0_0 | Self::V13_0_0Exfat => TargetFirmware::V13_0_0,
            Self::V13_1_0 | Self::V13_1_0Exfat => TargetFirmware::V13_1_0,
            Self::V14_0_0 | Self::V14_0_0Exfat => TargetFirmware::V14_0_0,
            Self::V15_0_0 | Self::V15_0_0Exfat => TargetFirmware::V15_0_0,
            Self::V16_0_0 | Self::V16_0_0Exfat => TargetFirmware::V16_0_0,
            Self::V16_0_3 | Self::V16_0_3Exfat => TargetFirmware::V16_0_3,
            Self::V17_0_0 | Self::V17_0_0Exfat => TargetFirmware::V17_0_0,
            Self::V18_0_0 | Self::V18_0_0Exfat => TargetFirmware::V18_0_0,
            Self::V18_1_0 | Self::V18_1_0Exfat => TargetFirmware::V18_1_0,
            Self::V19_0_0 | Self::V19_0_0Exfat => TargetFirmware::V19_0_0,
            Self::V20_0_0 | Self::V20_0_0Exfat => TargetFirmware::V20_0_0,
            Self::V20_1_0 | Self::V20_1_0Exfat => TargetFirmware::V20_1_0,
            Self::V21_0_0 | Self::V21_0_0Exfat => TargetFirmware::V21_0_0,
            Self::V21_2_0 | Self::V21_2_0Exfat => TargetFirmware::V21_2_0,
            Self::V22_0_0 | Self::V22_0_0Exfat => TargetFirmware::V22_0_0,
            Self::V22_5_0 | Self::V22_5_0Exfat => TargetFirmware::V22_5_0,
            Self::V23_0_0 | Self::V23_0_0Exfat => TargetFirmware::V23_0_0,
            Self::V23_5_0 | Self::V23_5_0Exfat => TargetFirmware::V23_5_0,
            Self::V23_6_0 | Self::V23_6_0Exfat => TargetFirmware::V23_6_0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_match_the_boot_loader() {
        for (i, version) in FsVersion::ALL.into_iter().enumerate() {
            assert_eq!(version as usize, i);
            assert_eq!(FsVersion::from_raw(i as u32), Some(version));
        }
        assert_eq!(FsVersion::V10_0_0 as u32, 29);
        assert_eq!(FsVersion::V23_6_0Exfat as u32, 76);
        assert_eq!(FsVersion::from_raw(77), None);
        assert_eq!(FsVersion::from_raw(u32::MAX), None);
    }

    #[test]
    fn versions_are_in_order() {
        let firmwares = FsVersion::ALL.map(FsVersion::firmware);
        assert!(firmwares.is_sorted());
        for (firmware, version) in firmwares.iter().zip(FsVersion::ALL) {
            assert_eq!(
                *firmware >= TargetFirmware::V10_0_0,
                version >= FsVersion::V10_0_0
            );
        }
    }
}
