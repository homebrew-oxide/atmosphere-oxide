// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

/// The number that names a device in driver interfaces.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct DeviceCode(u32);

impl DeviceCode {
    #[doc(alias = "InvalidDeviceCode")]
    pub const INVALID: Self = Self(0);

    pub const fn new(value: u32) -> Self {
        Self(value)
    }

    #[doc(alias = "GetInternalValue")]
    pub const fn value(self) -> u32 {
        self.0
    }
}
