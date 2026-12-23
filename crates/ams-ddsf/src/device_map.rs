// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_results::{Result, ddsf};

use crate::DeviceCode;

/// The devices of a driver with their codes.
#[derive(Debug)]
#[doc(alias = "DeviceCodeEntryManager")]
#[doc(alias = "DeviceCodeEntry")]
pub struct DeviceMap<D, const N: usize>([(DeviceCode, D); N]);

impl<D, const N: usize> DeviceMap<D, N> {
    /// If a code is there twice, the first device with it wins.
    pub const fn new(devices: [(DeviceCode, D); N]) -> Self {
        Self(devices)
    }

    /// Finds the device for a code, or fails with
    /// [`DEVICE_CODE_NOT_FOUND`](ddsf::DEVICE_CODE_NOT_FOUND).
    #[doc(alias = "FindDevice")]
    #[doc(alias = "FindDeviceCodeEntry")]
    pub fn find(&self, code: DeviceCode) -> Result<&D> {
        self.find_by(|entry, _| entry == code)
    }

    /// Finds the first device that fulfils a condition, or fails with
    /// [`DEVICE_CODE_NOT_FOUND`](ddsf::DEVICE_CODE_NOT_FOUND).
    pub fn find_by(&self, mut condition: impl FnMut(DeviceCode, &D) -> bool) -> Result<&D> {
        self.iter()
            .find(|(code, device)| condition(*code, device))
            .map(|(_, device)| device)
            .ok_or(ddsf::DEVICE_CODE_NOT_FOUND)
    }

    #[doc(alias = "ForEachEntry")]
    #[doc(alias = "ForEachDevice")]
    pub fn iter(&self) -> impl Iterator<Item = (DeviceCode, &D)> {
        self.0.iter().map(|(code, device)| (*code, device))
    }
}
