// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_common::TargetFirmware;
use ams_results::{Error, Result};
use ams_svc_user::MemoryInfo;
use bytemuck::Pod;

/// A type that travels in the raw data of a message.
///
/// Use [`values!`](crate::values) to implement it for a type that is [`Pod`]. Clients can send any
/// bytes, so an enumeration must be a wrapper around an integer.
pub trait Value: Copy + 'static {
    /// The type in the message, which has the size and the alignment of the value.
    type Raw: Pod;

    fn from_raw(raw: Self::Raw) -> Self;
    fn into_raw(self) -> Self::Raw;
}

/// Implements [`Value`] for types that are [`Pod`](bytemuck::Pod).
#[macro_export]
macro_rules! values {
    ($($type:ty),+ $(,)?) => {$(
        impl $crate::Value for $type {
            type Raw = Self;

            #[inline]
            fn from_raw(raw: Self) -> Self {
                raw
            }

            #[inline]
            fn into_raw(self) -> Self {
                self
            }
        }
    )+};
}

values!(
    u8, u16, u32, u64, u128, i8, i16, i32, i64, i128, f32, f64, MemoryInfo
);

impl<T: Pod, const N: usize> Value for [T; N] {
    type Raw = Self;

    fn from_raw(raw: Self) -> Self {
        raw
    }

    fn into_raw(self) -> Self {
        self
    }
}

impl Value for bool {
    type Raw = u8;

    /// Only the lowest bit counts.
    fn from_raw(raw: u8) -> Self {
        raw & 1 != 0
    }

    fn into_raw(self) -> u8 {
        self.into()
    }
}

impl Value for Result {
    type Raw = u32;

    fn from_raw(raw: u32) -> Self {
        Error::check(raw)
    }

    fn into_raw(self) -> u32 {
        Error::raw_result(self)
    }
}

impl Value for TargetFirmware {
    type Raw = u32;

    fn from_raw(raw: u32) -> Self {
        Self::from_raw(raw)
    }

    fn into_raw(self) -> u32 {
        self.raw()
    }
}
