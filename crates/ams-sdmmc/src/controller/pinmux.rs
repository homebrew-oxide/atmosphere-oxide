// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The function and the electrical settings of the pins of SDMMC1.

use ams_reg::{FieldSet, Register, Registers};
use ams_tegra::Switch;
use ams_tegra::pinmux::{
    AUX_E_SCHMT, AUX_LOCK, AUX_PUPD, AUX_SDMMC1_CLK, AUX_SDMMC1_CMD, AUX_SDMMC1_DAT0,
    AUX_SDMMC1_DAT1, AUX_SDMMC1_DAT2, AUX_SDMMC1_DAT3, AuxPupd, Pinmux,
};

use super::gpio::{GpioRegister, Pins};
use crate::{Environment, Location};

const PINMUX: Location<Pinmux> = Location::new(0x7000_0000);

/// Drives all pins high, which has to happen before the card loses power.
#[doc(alias = "PinAssignment_Sdmmc1OutputHigh")]
pub fn set_sdmmc1_output_high(environment: &impl Environment) {
    update(environment, AUX_SDMMC1_CLK, AUX_PUPD.value(AuxPupd::None));

    Pins::SDMMC1.write(environment, GpioRegister::Config, true);
    Pins::SDMMC1.write(environment, GpioRegister::Output, true);
    Pins::SDMMC1.write(environment, GpioRegister::OutputEnable, true);
    Pins::SDMMC1.read_back(environment, GpioRegister::OutputEnable);
}

/// Gives the pins back to the controller.
#[doc(alias = "PinAssignment_Sdmmc1ResetState")]
pub fn set_sdmmc1_reset_state(environment: &impl Environment) {
    Pins::SDMMC1.write(environment, GpioRegister::Config, false);
    Pins::SDMMC1.write(environment, GpioRegister::Output, false);
    Pins::SDMMC1.write(environment, GpioRegister::OutputEnable, false);
    Pins::SDMMC1.read_back(environment, GpioRegister::OutputEnable);

    update(
        environment,
        AUX_SDMMC1_CLK,
        AUX_PUPD.value(AuxPupd::PullDown),
    );
}

#[doc(alias = "PinAssignment_Sdmmc1SchmtEnable")]
#[doc(alias = "PinAssignment_Sdmmc1SchmtDisable")]
pub fn set_sdmmc1_schmitt_trigger(environment: &impl Environment, enable: bool) {
    let value = if enable {
        Switch::Enable
    } else {
        Switch::Disable
    };
    for pin in [
        AUX_SDMMC1_CLK,
        AUX_SDMMC1_CMD,
        AUX_SDMMC1_DAT3,
        AUX_SDMMC1_DAT2,
        AUX_SDMMC1_DAT1,
        AUX_SDMMC1_DAT0,
    ] {
        update(environment, pin, AUX_E_SCHMT.value(value));
    }
}

/// # Panics
///
/// Panics if the pin is locked.
#[doc(alias = "UpdatePinmuxPad")]
fn update(environment: &impl Environment, pin: Register<Pinmux>, fields: FieldSet<Pinmux>) {
    let registers = environment.registers(PINMUX);
    let value = registers.read(pin);
    assert!(
        AUX_LOCK.get(value) == Switch::Disable,
        "pin {pin:?} is locked"
    );
    registers.write(pin, fields.apply_to(value));
    registers.read(pin);
}
