// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use crate::Version;

/// The system version that the code runs on or was built for.
///
/// Versions compare in release order.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct TargetFirmware(u32);

macro_rules! versions {
    ($($name:ident = $major:literal, $minor:literal, $micro:literal;)*) => {
        impl TargetFirmware {
            $(pub const $name: Self = Self::new($major, $minor, $micro);)*

            /// Every known version, oldest first.
            pub const ALL: &[Self] = &[$(Self::$name),*];
        }
    };
}

versions! {
    V1_0_0 = 1, 0, 0;
    V2_0_0 = 2, 0, 0;
    V2_1_0 = 2, 1, 0;
    V2_2_0 = 2, 2, 0;
    V2_3_0 = 2, 3, 0;
    V3_0_0 = 3, 0, 0;
    V3_0_1 = 3, 0, 1;
    V3_0_2 = 3, 0, 2;
    V4_0_0 = 4, 0, 0;
    V4_0_1 = 4, 0, 1;
    V4_1_0 = 4, 1, 0;
    V5_0_0 = 5, 0, 0;
    V5_0_1 = 5, 0, 1;
    V5_0_2 = 5, 0, 2;
    V5_1_0 = 5, 1, 0;
    V6_0_0 = 6, 0, 0;
    V6_0_1 = 6, 0, 1;
    V6_1_0 = 6, 1, 0;
    V6_2_0 = 6, 2, 0;
    V7_0_0 = 7, 0, 0;
    V7_0_1 = 7, 0, 1;
    V8_0_0 = 8, 0, 0;
    V8_0_1 = 8, 0, 1;
    V8_1_0 = 8, 1, 0;
    V8_1_1 = 8, 1, 1;
    V9_0_0 = 9, 0, 0;
    V9_0_1 = 9, 0, 1;
    V9_1_0 = 9, 1, 0;
    V9_2_0 = 9, 2, 0;
    V10_0_0 = 10, 0, 0;
    V10_0_1 = 10, 0, 1;
    V10_0_2 = 10, 0, 2;
    V10_0_3 = 10, 0, 3;
    V10_0_4 = 10, 0, 4;
    V10_1_0 = 10, 1, 0;
    V10_1_1 = 10, 1, 1;
    V10_2_0 = 10, 2, 0;
    V11_0_0 = 11, 0, 0;
    V11_0_1 = 11, 0, 1;
    V12_0_0 = 12, 0, 0;
    V12_0_1 = 12, 0, 1;
    V12_0_2 = 12, 0, 2;
    V12_0_3 = 12, 0, 3;
    V12_1_0 = 12, 1, 0;
    V13_0_0 = 13, 0, 0;
    V13_1_0 = 13, 1, 0;
    V13_2_0 = 13, 2, 0;
    V13_2_1 = 13, 2, 1;
    V14_0_0 = 14, 0, 0;
    V14_1_0 = 14, 1, 0;
    V14_1_1 = 14, 1, 1;
    V14_1_2 = 14, 1, 2;
    V15_0_0 = 15, 0, 0;
    V15_0_1 = 15, 0, 1;
    V16_0_0 = 16, 0, 0;
    V16_0_1 = 16, 0, 1;
    V16_0_2 = 16, 0, 2;
    V16_0_3 = 16, 0, 3;
    V16_1_0 = 16, 1, 0;
    V17_0_0 = 17, 0, 0;
    V17_0_1 = 17, 0, 1;
    V18_0_0 = 18, 0, 0;
    V18_0_1 = 18, 0, 1;
    V18_1_0 = 18, 1, 0;
    V19_0_0 = 19, 0, 0;
    V19_0_1 = 19, 0, 1;
    V20_0_0 = 20, 0, 0;
    V20_0_1 = 20, 0, 1;
    V20_1_0 = 20, 1, 0;
    V20_1_1 = 20, 1, 1;
    V20_1_5 = 20, 1, 5;
    V20_2_0 = 20, 2, 0;
    V20_3_0 = 20, 3, 0;
    V20_4_0 = 20, 4, 0;
    V20_5_0 = 20, 5, 0;
    V21_0_0 = 21, 0, 0;
    V21_0_1 = 21, 0, 1;
    V21_1_0 = 21, 1, 0;
    V21_2_0 = 21, 2, 0;
    V22_0_0 = 22, 0, 0;
    V22_1_0 = 22, 1, 0;
    V22_5_0 = 22, 5, 0;
    V23_0_0 = 23, 0, 0;
    V23_0_1 = 23, 0, 1;
    V23_5_0 = 23, 5, 0;
    V23_6_0 = 23, 6, 0;
}

impl TargetFirmware {
    pub const MIN: Self = Self::new(0, 0, 0);
    /// The newest supported version, which is the default build target.
    pub const CURRENT: Self = Self::V23_6_0;
    pub const MAX: Self = Self::CURRENT;

    #[doc(alias = "ATMOSPHERE_TARGET_FIRMWARE")]
    pub const fn new(major: u8, minor: u8, micro: u8) -> Self {
        Self::with_revision(major, minor, micro, 0)
    }

    #[doc(alias = "ATMOSPHERE_TARGET_FIRMWARE_WITH_REVISION")]
    pub const fn with_revision(major: u8, minor: u8, micro: u8, revision: u8) -> Self {
        Self(u32::from_be_bytes([major, minor, micro, revision]))
    }

    /// Takes the encoding that the secure monitor and the system settings use.
    pub const fn from_raw(raw: u32) -> Self {
        Self(raw)
    }

    pub const fn raw(self) -> u32 {
        self.0
    }

    pub const fn version(self) -> Version {
        let [major, minor, micro, _] = self.0.to_be_bytes();
        Version::new(major, minor, micro)
    }

    pub const fn revision(self) -> u8 {
        self.0 as u8
    }
}

impl From<Version> for TargetFirmware {
    fn from(version: Version) -> Self {
        Self::new(version.major, version.minor, version.micro)
    }
}

impl fmt::Display for TargetFirmware {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.version().fmt(f)
    }
}

impl fmt::Debug for TargetFirmware {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "TargetFirmware({self})")
    }
}
