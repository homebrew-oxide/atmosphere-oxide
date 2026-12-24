// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_i2c::Device;
use ams_os::thread;
use ams_powctl::retry;
use ams_results::Result;
use ams_util::TimeSpan;

/// The addresses of the registers.
mod register {
    pub const INTERRUPTS: u8 = 0x00;
    pub const INTERRUPT_MASK: u8 = 0x01;
    pub const UPDATE: u8 = 0x04;
}

/// The clock in the MAX77620 with its alarms.
#[derive(Debug)]
#[doc(alias = "RtcDriver")]
pub struct Rtc<D>(D);

impl<D: Device> Rtc<D> {
    pub const fn new(device: D) -> Self {
        Self(device)
    }

    /// Returns which alarms went off. The chip forgets it then.
    #[doc(alias = "GetRtcIntr")]
    pub fn interrupts(&self) -> Result<u8> {
        retry(|| self.0.read_register(register::INTERRUPTS))
    }

    /// Returns which alarms are masked, after the chip has updated the register.
    #[doc(alias = "GetRtcIntrM")]
    #[doc(alias = "ReadRtcRegister")]
    pub fn interrupt_mask(&self) -> Result<u8> {
        const READ_BUFFER_UPDATE: u8 = 0x10;
        retry(|| self.0.write_register(register::UPDATE, READ_BUFFER_UPDATE))?;
        thread::sleep(TimeSpan::from_millis(16));
        retry(|| self.0.read_register(register::INTERRUPT_MASK))
    }
}
