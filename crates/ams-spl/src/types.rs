// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use ams_sf::values;
use bytemuck::{Pod, Zeroable};

#[doc(alias = "AesKeySize")]
pub const AES_KEY_SIZE: usize = 0x10;
#[doc(alias = "AesBlockSize")]
pub const AES_BLOCK_SIZE: usize = 0x10;

macro_rules! keys {
    ($($(#[$meta:meta])* $name:ident,)+) => {$(
        $(#[$meta])*
        #[derive(Clone, Copy, Default, PartialEq, Eq, Pod, Zeroable)]
        #[repr(transparent)]
        pub struct $name(pub [u8; AES_KEY_SIZE]);

        values!($name);
    )+};
}

keys! {
    /// A key that only the security engine can use, sealed by the secure monitor until the next boot.
    AccessKey,
    /// A key that the program can use itself.
    AesKey,
    /// Encrypted data that a key comes from.
    KeySource,
    /// The initial vector or the counter for a cipher.
    IvCtr,
    /// A message authentication code.
    Cmac,
}

macro_rules! hide_in_debug {
    ($($name:ident),+) => {$(
        /// Does not show the key.
        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_tuple(stringify!($name)).finish_non_exhaustive()
            }
        }
    )+};
}

hide_in_debug!(AccessKey, AesKey);

macro_rules! show_in_debug {
    ($($name:ident),+) => {$(
        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!(stringify!($name), "({:032x})"), u128::from_be_bytes(self.0))
            }
        }
    )+};
}

show_in_debug!(KeySource, IvCtr, Cmac);

/// The generation of the processor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum SocType {
    #[doc(alias = "SocType_Erista")]
    Erista = 0,
    #[doc(alias = "SocType_Mariko")]
    Mariko = 1,
}

/// How the memory is divided between applications, applets and the system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum MemoryArrangement {
    #[doc(alias = "MemoryArrangement_Standard")]
    Standard = 0,
    #[doc(alias = "MemoryArrangement_StandardForAppletDev")]
    StandardForAppletDev = 1,
    #[doc(alias = "MemoryArrangement_StandardForSystemDev")]
    StandardForSystemDev = 2,
    #[doc(alias = "MemoryArrangement_Expanded")]
    Expanded = 3,
    #[doc(alias = "MemoryArrangement_ExpandedForAppletDev")]
    ExpandedForAppletDev = 4,
    /// Not an official value. `pm` uses it to support versions before 6.0.0, where programs can ask
    /// it for the arrangement.
    #[doc(alias = "MemoryArrangement_Dynamic")]
    Dynamic = 5,
}

impl MemoryArrangement {
    #[doc(alias = "MemoryArrangement_Count")]
    pub const COUNT: usize = 6;

    /// Finds the arrangement for the value of
    /// [`ConfigItem::MEMORY_MODE`](crate::ConfigItem::MEMORY_MODE).
    pub const fn from_memory_mode(mode: u64) -> Self {
        match mode & 0x3F {
            2 => Self::StandardForAppletDev,
            3 => Self::StandardForSystemDev,
            17 => Self::Expanded,
            18 => Self::ExpandedForAppletDev,
            _ => Self::Standard,
        }
    }
}

/// Why the console started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum BootReason {
    #[doc(alias = "BootReason_Unknown")]
    Unknown = 0,
    #[doc(alias = "BootReason_AcOk")]
    AcOk = 1,
    #[doc(alias = "BootReason_OnKey")]
    OnKey = 2,
    #[doc(alias = "BootReason_RtcAlarm1")]
    RtcAlarm1 = 3,
    #[doc(alias = "BootReason_RtcAlarm2")]
    RtcAlarm2 = 4,
}

/// Why the console started, with the registers that tell it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C, align(4))]
pub struct BootReasonValue {
    /// The interrupts of the power chip.
    pub power_intr: u8,
    /// The interrupts of the clock.
    pub rtc_intr: u8,
    /// Why the power chip turned off last.
    pub nv_erc: u8,
    /// A [`BootReason`].
    pub boot_reason: u8,
}

const _: () = assert!(size_of::<BootReasonValue>() == size_of::<u32>());

values!(BootReasonValue);

#[cfg(test)]
mod tests {
    extern crate std;

    use std::format;

    use super::*;

    #[test]
    fn debug_output_has_no_keys() {
        let bytes = [0xAB; 16];
        assert_eq!(format!("{:?}", AccessKey(bytes)), "AccessKey(..)");
        assert_eq!(format!("{:?}", AesKey(bytes)), "AesKey(..)");
        let source = format!("{:?}", KeySource([1; 16]));
        assert_eq!(source, "KeySource(01010101010101010101010101010101)");
    }

    #[test]
    fn finds_the_memory_arrangement() {
        for (mode, expected) in [
            (1, MemoryArrangement::Standard),
            (2, MemoryArrangement::StandardForAppletDev),
            (3, MemoryArrangement::StandardForSystemDev),
            (17, MemoryArrangement::Expanded),
            (18, MemoryArrangement::ExpandedForAppletDev),
            (0x51, MemoryArrangement::Expanded),
            (33, MemoryArrangement::Standard),
        ] {
            assert_eq!(MemoryArrangement::from_memory_mode(mode), expected);
        }
    }
}
