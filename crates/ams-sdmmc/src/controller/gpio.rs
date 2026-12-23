// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The pins that turn the SD card slot on and off.

use ams_reg::{Register, Registers, registers};

use crate::{Environment, Location};

const GPIO: Location<Gpio> = Location::new(0x6000_D000);

registers! {
    /// The controllers for general purpose pins.
    pub block Gpio: 0x1000;
}

/// A register that has one bit per pin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "GpioRegisterType")]
pub enum GpioRegister {
    /// Whether the pin is not used by another function.
    Config = 0x00,
    /// Whether the pin is an output.
    OutputEnable = 0x10,
    Output = 0x20,
}

/// Pins of one port, which has eight of them.
#[derive(Clone, Copy, Debug)]
pub struct Pins {
    port: u8,
    mask: u8,
}

impl Pins {
    /// The power of the SD card slot.
    #[doc(alias = "GpioPadName_PowSdEn")]
    pub const POWER_SD_ENABLE: Self = Self {
        port: 4,
        mask: 1 << 4,
    };
    /// Clock, command and data lines of SDMMC1.
    #[doc(alias = "Sdmmc1ClkCmdDat03PadMask")]
    pub const SDMMC1: Self = Self {
        port: 12,
        mask: 0x3F,
    };

    const fn register(self, register: GpioRegister) -> Register<Gpio> {
        let port = self.port as usize;
        Register::new(0x100 * (port / 4) + register as usize + 4 * (port % 4))
    }

    /// Writes the same value for all pins.
    #[doc(alias = "SetMaskedBits")]
    pub fn write(self, environment: &impl Environment, register: GpioRegister, value: bool) {
        // Writes here change only the pins that are in the upper byte.
        const MASKED_WRITE: usize = 0x80;

        let bits = if value { self.mask } else { 0 };
        environment.registers(GPIO).write(
            self.register(register).add(MASKED_WRITE),
            u32::from(self.mask) << 8 | u32::from(bits),
        );
    }

    /// Makes sure that earlier writes took effect.
    pub fn read_back(self, environment: &impl Environment, register: GpioRegister) {
        environment.registers(GPIO).read(self.register(register));
    }
}
