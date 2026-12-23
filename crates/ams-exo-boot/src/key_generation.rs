// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Numbers of the master keys. Some system versions bring a new one.

macro_rules! generations {
    ($($name:ident = $value:literal;)*) => {
        $(pub const $name: usize = $value;)*
        #[doc(alias = "KeyGeneration_Count")]
        pub const COUNT: usize = [$($value),*].len();
    };
}

generations! {
    V1_0_0 = 0x00;
    V3_0_0 = 0x01;
    V3_0_1 = 0x02;
    V4_0_0 = 0x03;
    V5_0_0 = 0x04;
    V6_0_0 = 0x05;
    V6_2_0 = 0x06;
    V7_0_0 = 0x07;
    V8_1_0 = 0x08;
    V9_0_0 = 0x09;
    V9_1_0 = 0x0A;
    V12_1_0 = 0x0B;
    V13_0_0 = 0x0C;
    V14_0_0 = 0x0D;
    V15_0_0 = 0x0E;
    V16_0_0 = 0x0F;
    V17_0_0 = 0x10;
    V18_0_0 = 0x11;
    V19_0_0 = 0x12;
    V20_0_0 = 0x13;
    V21_0_0 = 0x14;
    V22_0_0 = 0x15;
    V23_0_0 = 0x16;
}

#[doc(alias = "KeyGeneration_Current")]
pub const CURRENT: usize = COUNT - 1;
/// How many generations the storage formats have room for.
#[doc(alias = "KeyGeneration_Max")]
pub const MAX: usize = 0x20;

#[doc(alias = "OldMasterKeyCount")]
pub const OLD_MASTER_KEY_COUNT: usize = COUNT - 1;
/// Keys for a single console changed for the first time in 4.0.0.
#[doc(alias = "OldDeviceMasterKeyCount")]
pub const OLD_DEVICE_MASTER_KEY_COUNT: usize = COUNT - V4_0_0;

const _: () = assert!(CURRENT == V23_0_0 && COUNT <= MAX);

#[doc(alias = "IsValidKeyGeneration")]
pub const fn is_valid(generation: usize) -> bool {
    generation <= CURRENT
}

#[doc(alias = "IsValidDeviceUniqueKeyGeneration")]
pub const fn is_valid_for_device_unique_keys(generation: usize) -> bool {
    generation == V1_0_0 || (V4_0_0 <= generation && generation <= CURRENT)
}
