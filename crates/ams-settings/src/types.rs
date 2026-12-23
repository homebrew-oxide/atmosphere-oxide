// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::cmp::Ordering;
use core::fmt;

use ams_sf::{TargetFirmware, values};
use bytemuck::{Pod, Zeroable};

/// Returns the bytes before the first zero.
pub(crate) fn until_zero(bytes: &[u8]) -> &[u8] {
    bytes.split(|&byte| byte == 0).next().unwrap_or_default()
}

macro_rules! names {
    ($($(#[$meta:meta])* $name:ident;)+) => {$(
        $(#[$meta])*
        #[derive(Clone, Copy, PartialEq, Eq, Pod, Zeroable)]
        #[repr(transparent)]
        pub struct $name([u8; 0x48]);

        impl $name {
            pub const MAX_LENGTH: usize = 0x40;

            /// # Panics
            ///
            /// If the text is longer than [`MAX_LENGTH`](Self::MAX_LENGTH).
            pub const fn new(text: &str) -> Self {
                match Self::from_bytes(text.as_bytes()) {
                    Some(name) => name,
                    None => panic!("the text is too long"),
                }
            }

            /// Returns nothing if there are more bytes than [`MAX_LENGTH`](Self::MAX_LENGTH).
            pub const fn from_bytes(bytes: &[u8]) -> Option<Self> {
                if bytes.len() > Self::MAX_LENGTH {
                    return None;
                }
                let mut name = [0; 0x48];
                name.split_at_mut(bytes.len()).0.copy_from_slice(bytes);
                Some(Self(name))
            }

            /// Returns the text without the zeros at the end.
            pub fn as_bytes(&self) -> &[u8] {
                until_zero(&self.0)
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!(stringify!($name), "({})"), self.as_bytes().escape_ascii())
            }
        }
    )+};
}

names! {
    /// The name of a group of settings for developers, often that of a system module.
    SettingsName;
    /// The key of a setting in its group.
    SettingsItemKey;
}

macro_rules! numbers {
    ($(
        $(#[$meta:meta])*
        pub struct $name:ident {
            $($(#[$value_meta:meta])* $value:ident = $number:expr,)+
        }
    )+) => {$(
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Pod, Zeroable)]
        #[repr(transparent)]
        pub struct $name(pub i32);

        impl $name {
            $($(#[$value_meta])* pub const $value: Self = Self($number);)+
        }

        values!($name);
    )+};
}

numbers! {
    /// A region of games. The numbers are those that a program gets from the settings.
    pub struct RegionCode {
        JAPAN = 0,
        AMERICA = 1,
        EUROPE = 2,
        AUSTRALIA = 3,
        CHINA = 4,
        KOREA = 5,
        TAIWAN = 6,
    }

    /// The region that the user chose, with the names that the system has for it.
    #[doc(alias = "settings::system::RegionCode")]
    pub struct SystemRegionCode {
        JAPAN = 0,
        USA = 1,
        EUROPE = 2,
        AUSTRALIA = 3,
        HONG_KONG_TAIWAN_KOREA = 4,
        CHINA = 5,
    }

    /// Whether reports of errors may leave the console.
    pub struct ErrorReportSharePermission {
        NOT_CONFIRMED = 0,
        GRANTED = 1,
        DENIED = 2,
    }

    /// Which online services the console uses.
    pub struct PlatformRegion {
        INVALID = 0,
        GLOBAL = 1,
        CHINA = 2,
    }

    pub struct ProductModel {
        INVALID = 0,
        NX = 1,
    }
}

impl RegionCode {
    #[doc(alias = "IsValidRegionCode")]
    pub const fn is_valid(self) -> bool {
        Self::JAPAN.0 <= self.0 && self.0 <= Self::TAIWAN.0
    }
}

/// The version of the installed system.
///
/// Two of them are equal if their numbers are. The texts and the revision do not count.
#[doc(alias("SetSysFirmwareVersion", "settings::system::FirmwareVersion"))]
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C, align(4))]
pub struct FirmwareVersion {
    pub major: u8,
    pub minor: u8,
    pub micro: u8,
    padding1: u8,
    pub revision_major: u8,
    pub revision_minor: u8,
    padding2: [u8; 2],
    pub platform: [u8; 0x20],
    #[doc(alias = "revision")]
    pub version_hash: [u8; 0x40],
    pub display_version: [u8; 0x18],
    #[doc(alias = "display_name")]
    pub display_title: [u8; 0x80],
}

impl FirmwareVersion {
    #[doc(alias("GetVersion", "GetComparableVersion"))]
    pub const fn target_firmware(&self) -> TargetFirmware {
        TargetFirmware::new(self.major, self.minor, self.micro)
    }

    /// Returns the version as the user sees it. System modules in the middle add text to it.
    pub fn display_version(&self) -> &[u8] {
        until_zero(&self.display_version)
    }
}

impl PartialEq for FirmwareVersion {
    fn eq(&self, other: &Self) -> bool {
        self.target_firmware() == other.target_firmware()
    }
}

impl Eq for FirmwareVersion {}

impl PartialOrd for FirmwareVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for FirmwareVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        self.target_firmware().cmp(&other.target_firmware())
    }
}

impl fmt::Debug for FirmwareVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "FirmwareVersion({}.{}.{}-{}.{})",
            self.major, self.minor, self.micro, self.revision_major, self.revision_minor
        )
    }
}

macro_rules! texts {
    ($($(#[$meta:meta])* $name:ident: $size:literal;)+) => {$(
        $(#[$meta])*
        #[derive(Clone, Copy, PartialEq, Eq, Pod, Zeroable)]
        #[repr(transparent)]
        pub struct $name(pub [u8; $size]);

        impl $name {
            /// Returns the text without the zeros at the end.
            pub fn as_bytes(&self) -> &[u8] {
                until_zero(&self.0)
            }
        }

        values!($name);

        /// Does not show the text, because it identifies the console.
        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_tuple(stringify!($name)).finish_non_exhaustive()
            }
        }
    )+};
}

texts! {
    SerialNumber: 0x18;
    /// Tells which parts are in the console.
    ConfigurationId1: 30;
}

macro_rules! certificates {
    ($($name:ident: $size:literal;)+) => {$(
        #[derive(Clone, Copy, PartialEq, Eq, Pod, Zeroable)]
        #[repr(transparent)]
        pub struct $name(pub [u8; $size]);

        /// Does not show the certificate, because it identifies the console.
        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_tuple(stringify!($name)).finish_non_exhaustive()
            }
        }
    )+};
}

certificates! {
    EccP256DeviceCertificate: 0x180;
    EccB233DeviceCertificate: 0x180;
    Rsa2048DeviceCertificate: 0x240;
}

/// A controller or another Bluetooth device that the console knows.
#[doc(alias = "SetSysBluetoothDevicesSettings")]
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct BluetoothDevicesSettings {
    pub address: [u8; 6],
    /// The name before 13.0.0.
    pub name: [u8; 0x20],
    pub class_of_device: [u8; 3],
    pub link_key: [u8; 0x10],
    pub link_key_present: u8,
    pub version: u16,
    pub trusted_services: u32,
    pub vid: u16,
    pub pid: u16,
    pub sub_class: u8,
    pub attribute_mask: u8,
    pub descriptor_length: u16,
    pub descriptor: [u8; 0x80],
    pub key_type: u8,
    pub device_type: u8,
    pub brr_size: u16,
    pub brr: [u8; 9],
    reserved0: u8,
    /// The name since 13.0.0.
    pub name2: [u8; 0xF9],
    reserved1: [u8; 0x31],
}

/// Does not show the keys.
impl fmt::Debug for BluetoothDevicesSettings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BluetoothDevicesSettings")
            .field("address", &self.address)
            .field("vid", &self.vid)
            .field("pid", &self.pid)
            .finish_non_exhaustive()
    }
}

const _: () = {
    assert!(size_of::<FirmwareVersion>() == 0x100);
    assert!(core::mem::offset_of!(FirmwareVersion, display_version) == 0x68);
    assert!(size_of::<BluetoothDevicesSettings>() == 0x200);
    assert!(core::mem::offset_of!(BluetoothDevicesSettings, name2) == 0xD6);
};
