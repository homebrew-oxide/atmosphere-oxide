// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Power of the SD card slot.

use ams_reg::Registers;
use ams_results::{Result, pcv};
use ams_tegra::Switch;
use ams_tegra::pmc::{NO_IOPOWER, NO_IOPOWER_SDMMC1, PWR_DET_VAL, PWR_DET_VAL_SDMMC1, Pmc};

use super::gpio::{GpioRegister, Pins};
use super::regulator::Regulator;
use crate::{BusPower, Environment, Location};

const PMC: Location<Pmc> = Location::new(0x7000_E400);

#[derive(Debug)]
#[doc(alias = "PowerController")]
pub struct SdCardPower {
    bus_power: BusPower,
    regulator: Regulator,
}

impl SdCardPower {
    pub const fn new() -> Self {
        Self {
            bus_power: BusPower::Off,
            regulator: Regulator::new(),
        }
    }

    pub fn initialize(&mut self, environment: &impl Environment) {
        self.bus_power = BusPower::Off;

        let pin = Pins::POWER_SD_ENABLE;
        pin.write(environment, GpioRegister::Config, true);
        pin.read_back(environment, GpioRegister::Config);
        set_card_power(environment, false);
        pin.write(environment, GpioRegister::OutputEnable, true);
        pin.read_back(environment, GpioRegister::OutputEnable);
    }

    /// Turns on the card with 3.3 V on the bus.
    pub fn power_on(&mut self, environment: &impl Environment) {
        debug_assert!(self.bus_power == BusPower::Off);
        if self.bus_power != BusPower::Off {
            return;
        }

        set_pad_power(environment, true);
        set_card_power(environment, true);
        environment.wait_us(10_000);

        set_pad_voltage(environment, BusPower::V3_3);
        self.regulator.set_microvolts(environment, 3_300_000);
        self.regulator.set_enabled(environment, true);
        environment.wait_us(130);
        self.bus_power = BusPower::V3_3;
    }

    /// Turns off the card. The bus must have 1.8 V.
    pub fn power_off(&mut self, environment: &impl Environment) -> Result {
        debug_assert!(self.bus_power == BusPower::V1_8);
        match self.bus_power {
            BusPower::Off => return Ok(()),
            BusPower::V3_3 => return Err(pcv::ILLEGAL_REQUEST),
            BusPower::V1_8 => {}
        }

        self.regulator.set_enabled(environment, false);
        environment.wait_us(4_000);
        set_card_power(environment, false);
        environment.wait_us(239_000);

        set_pad_power(environment, false);
        set_pad_voltage(environment, BusPower::V3_3);
        self.bus_power = BusPower::Off;
        Ok(())
    }

    /// Changes the bus from 3.3 V to 1.8 V.
    pub fn lower_bus_power(&mut self, environment: &impl Environment) {
        debug_assert!(self.bus_power == BusPower::V3_3);
        if self.bus_power != BusPower::V3_3 {
            return;
        }

        self.regulator.set_microvolts(environment, 1_800_000);
        self.regulator.set_enabled(environment, true);
        environment.wait_us(150);
        set_pad_voltage(environment, BusPower::V1_8);
        self.bus_power = BusPower::V1_8;
    }
}

fn set_card_power(environment: &impl Environment, on: bool) {
    let pin = Pins::POWER_SD_ENABLE;
    pin.write(environment, GpioRegister::Output, on);
    pin.read_back(environment, GpioRegister::Output);
}

/// Tells the pads which voltage the bus has.
#[doc(alias = "SetSdmmcIoMode")]
fn set_pad_voltage(environment: &impl Environment, bus_power: BusPower) {
    let is_high = match bus_power {
        BusPower::V3_3 => Switch::Enable,
        _ => Switch::Disable,
    };
    let registers = environment.registers(PMC);
    registers.modify(PWR_DET_VAL, PWR_DET_VAL_SDMMC1.value(is_high));
    registers.read(PWR_DET_VAL);
}

#[doc(alias = "ControlRailSdmmc1Io")]
fn set_pad_power(environment: &impl Environment, on: bool) {
    let is_off = if on { Switch::Disable } else { Switch::Enable };
    let registers = environment.registers(PMC);
    registers.modify(NO_IOPOWER, NO_IOPOWER_SDMMC1.value(is_off));
    registers.read(NO_IOPOWER);
}
