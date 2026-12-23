// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The regulator that supplies the bus of the SD card.

use ams_reg::Registers;
use ams_tegra::i2c::{self, BusClearConfigBcStopCond, BusClearConfigBcTerminate, I2c};
use ams_tegra::i2c::{Direction, I2cCnfgDebounceCnt, I2cStatusBusy, I2cStatusCmd1Stat, Start};
use ams_tegra::{Flag, Switch};

use crate::{Environment, Location};

const I2C5: Location<I2c> = Location::new(0x7000_D000);

/// The MAX77620, which has the regulator.
const DEVICE_ADDRESS: u32 = 0x3C;
/// The register for the voltage of the second low dropout regulator.
const VOLTAGE_REGISTER: u8 = 0x27;
const VOLTAGE_MASK: u8 = 0x3F;
const ENABLE_MASK: u8 = 0xC0;

const MIN_MICROVOLTS: u32 = 800_000;
const MAX_MICROVOLTS: u32 = 3_300_000;
const STEP_MICROVOLTS: u32 = 50_000;

/// The connection to the regulator.
#[derive(Debug)]
#[doc(alias = "max7762x")]
pub struct Regulator {
    is_bus_ready: bool,
}

impl Regulator {
    pub const fn new() -> Self {
        Self {
            is_bus_ready: false,
        }
    }

    /// # Panics
    ///
    /// Panics if the regulator does not answer.
    #[doc(alias = "SetSdCardVoltageEnabled")]
    pub fn set_enabled(&mut self, environment: &impl Environment, enable: bool) {
        let bits = if enable { ENABLE_MASK } else { 0 };
        self.update(environment, ENABLE_MASK, bits);
    }

    /// # Panics
    ///
    /// Panics if the regulator does not support the voltage or does not answer.
    #[doc(alias = "SetSdCardVoltageValue")]
    pub fn set_microvolts(&mut self, environment: &impl Environment, microvolts: u32) {
        assert!((MIN_MICROVOLTS..=MAX_MICROVOLTS).contains(&microvolts));
        let steps = (microvolts - MIN_MICROVOLTS).div_ceil(STEP_MICROVOLTS) as u8;
        self.update(environment, VOLTAGE_MASK, steps);
    }

    fn update(&mut self, environment: &impl Environment, mask: u8, bits: u8) {
        if !self.is_bus_ready {
            initialize_bus(environment);
            self.is_bus_ready = true;
        }

        let old = query(environment, VOLTAGE_REGISTER).expect("the regulator does not answer");
        let new = old & !mask | bits & mask;
        assert!(
            send(environment, VOLTAGE_REGISTER, new),
            "the regulator does not answer"
        );
        environment.wait_us(1);
    }
}

/// Applies the settings that were written before.
fn load_config(environment: &impl Environment) {
    let registers = environment.registers(I2C5);
    // The reserved bit has no documented meaning, but the vendor sets it.
    registers.write_fields(
        i2c::CONFIG_LOAD,
        i2c::CONFIG_LOAD_RESERVED_BIT_5.value(1)
            | i2c::CONFIG_LOAD_TIMEOUT_CONFIG_LOAD.value(Switch::Enable)
            | i2c::CONFIG_LOAD_SLV_CONFIG_LOAD.value(Switch::Disable)
            | i2c::CONFIG_LOAD_MSTR_CONFIG_LOAD.value(Switch::Enable),
    );

    for _ in 0..20 {
        if registers.get(i2c::CONFIG_LOAD, i2c::CONFIG_LOAD_MSTR_CONFIG_LOAD) == Switch::Disable {
            return;
        }
        environment.wait_us(1);
    }
}

fn initialize_bus(environment: &impl Environment) {
    /// Divides the clock of 19.2 MHz to 400 kHz with 8 clocks per bit.
    const DIVISOR: u32 = 19_200u32.div_ceil(8 * 400);

    let registers = environment.registers(I2C5);
    registers.write_fields(
        i2c::CLK_DIVISOR_REGISTER,
        i2c::CLK_DIVISOR_REGISTER_STD_FAST_MODE.value(DIVISOR - 1)
            | i2c::CLK_DIVISOR_REGISTER_HSMODE.value(1),
    );

    registers.write_fields(
        i2c::BUS_CLEAR_CONFIG,
        i2c::BUS_CLEAR_CONFIG_BC_SCLK_THRESHOLD.value(9)
            | i2c::BUS_CLEAR_CONFIG_BC_STOP_COND.value(BusClearConfigBcStopCond::NoStop)
            | i2c::BUS_CLEAR_CONFIG_BC_TERMINATE.value(BusClearConfigBcTerminate::Immediate)
            | i2c::BUS_CLEAR_CONFIG_BC_ENABLE.value(Switch::Enable),
    );
    load_config(environment);
    let done = i2c::INTERRUPT_STATUS_REGISTER_BUS_CLEAR_DONE.value(Flag::Set);
    for _ in 0..10 {
        if registers.has(i2c::INTERRUPT_STATUS_REGISTER, done) {
            break;
        }
        environment.wait_us(25);
    }
    registers.read(i2c::BUS_CLEAR_STATUS);

    let status = registers.read(i2c::INTERRUPT_STATUS_REGISTER);
    registers.write(i2c::INTERRUPT_STATUS_REGISTER, status);
}

/// Runs a transfer with the regulator and returns whether it answered.
fn transfer(environment: &impl Environment, direction: Direction, size: u32) -> bool {
    let registers = environment.registers(I2C5);
    registers.write_fields(
        i2c::I2C_CNFG,
        i2c::I2C_CNFG_DEBOUNCE_CNT.value(I2cCnfgDebounceCnt::Debounce4t)
            | i2c::I2C_CNFG_NEW_MASTER_FSM.value(Switch::Enable)
            | i2c::I2C_CNFG_CMD1.value(direction)
            | i2c::I2C_CNFG_LENGTH.value(size - 1),
    );
    load_config(environment);
    registers.modify(i2c::I2C_CNFG, i2c::I2C_CNFG_SEND.value(Start::Go));

    while registers.get(i2c::I2C_STATUS, i2c::I2C_STATUS_BUSY) != I2cStatusBusy::NotBusy {}

    registers.get(i2c::I2C_STATUS, i2c::I2C_STATUS_CMD1_STAT)
        == I2cStatusCmd1Stat::Sl1XferSuccessful
}

fn select_device(environment: &impl Environment, direction: Direction) {
    environment.registers(I2C5).write_fields(
        i2c::I2C_CMD_ADDR0,
        i2c::I2C_CMD_ADDR0_7BIT_ADDR.value(DEVICE_ADDRESS)
            | i2c::I2C_CMD_ADDR0_7BIT_RW.value(direction),
    );
}

/// Writes up to four bytes.
fn write(environment: &impl Environment, bytes: &[u8]) -> bool {
    let mut word = [0; 4];
    word[..bytes.len()].copy_from_slice(bytes);

    select_device(environment, Direction::Write);
    environment
        .registers(I2C5)
        .write(i2c::I2C_CMD_DATA1, u32::from_le_bytes(word));
    transfer(environment, Direction::Write, bytes.len() as u32)
}

fn query(environment: &impl Environment, register: u8) -> Option<u8> {
    if !write(environment, &[register]) {
        return None;
    }
    select_device(environment, Direction::Read);
    transfer(environment, Direction::Read, 1)
        .then(|| environment.registers(I2C5).read(i2c::I2C_CMD_DATA1) as u8)
}

fn send(environment: &impl Environment, register: u8, value: u8) -> bool {
    write(environment, &[register, value])
}
