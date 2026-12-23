// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Numbers and results of the calls to the secure monitor.
//!
//! Both sides of a call can use this crate, because it has no other parts of the system in it.
//! `ams-spl` has functions that make the calls.

#![no_std]
#![forbid(unsafe_code)]

mod config;
mod function;
mod result;

pub use config::{ConfigItem, HardwareState, HardwareType, RetailInteractiveDisplayState};
pub use function::{
    CipherMode, DeviceUniqueDataMode, EsDeviceUniqueKeyType, Function, StorageKeyMode, aes_mode,
    es_device_unique_key_option,
};
pub use result::check;

/// The number of registers that a call passes in each direction. The first one has the number of the
/// function, and later the result.
pub const REGISTER_COUNT: usize = 8;

/// Declares an integer with named values, because the other side of a call can send any number.
macro_rules! open_enum {
    (
        $(#[$meta:meta])*
        pub struct $name:ident($type:ty) { $($(#[$value_meta:meta])* $value:ident = $number:expr,)+ }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        #[repr(transparent)]
        pub struct $name(pub $type);

        impl $name {
            $($(#[$value_meta])* pub const $value: Self = Self($number);)+
        }

        impl core::fmt::Debug for $name {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                match *self {
                    $(Self::$value => f.write_str(stringify!($value)),)+
                    Self(value) => write!(f, concat!(stringify!($name), "({:#x})"), value),
                }
            }
        }
    };
}

pub(crate) use open_enum;
