// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Accesses to the registers for one pin.
//!
//! Every write is followed by a read, which makes sure that the write has arrived.

use ams_reg::{FieldSet, Register, Registers};
use ams_tegra::gpio::{Gpio, Pin};

use crate::{Direction, InterruptMode, Value};

fn write_bit(registers: &impl Registers<Gpio>, pin: Pin, register: Register<Gpio>, is_set: bool) {
    let (masked, value) = pin.masked_write(register, is_set);
    registers.write(masked, value);
    registers.read(register);
}

fn read_bit(registers: &impl Registers<Gpio>, pin: Pin, register: Register<Gpio>) -> bool {
    registers.read(register) & 1 << pin.index() != 0
}

/// Takes a pin away from its special function.
pub fn configure(registers: &impl Registers<Gpio>, pin: Pin) {
    write_bit(registers, pin, pin.port().config(), true);
}

pub fn direction(registers: &impl Registers<Gpio>, pin: Pin) -> Direction {
    if read_bit(registers, pin, pin.port().output_enable()) {
        Direction::Output
    } else {
        Direction::Input
    }
}

pub fn set_direction(registers: &impl Registers<Gpio>, pin: Pin, direction: Direction) {
    let is_output = direction == Direction::Output;
    write_bit(registers, pin, pin.port().output_enable(), is_output);
}

pub fn value(registers: &impl Registers<Gpio>, pin: Pin) -> Value {
    if read_bit(registers, pin, pin.port().input()) {
        Value::High
    } else {
        Value::Low
    }
}

pub fn set_value(registers: &impl Registers<Gpio>, pin: Pin, value: Value) {
    write_bit(registers, pin, pin.port().output(), value == Value::High);
}

/// Three bits for each pin tell the active level, whether edges count, and whether both edges do.
#[doc(alias = "InternalInterruptMode_Mask")]
const INTERRUPT_MODE_MASK: u32 = 0x01_0101;

const fn interrupt_mode_bits(mode: InterruptMode) -> u32 {
    match mode {
        InterruptMode::LowLevel => 0x00_0000,
        InterruptMode::HighLevel => 0x00_0001,
        InterruptMode::RisingEdge => 0x00_0101,
        InterruptMode::FallingEdge => 0x00_0100,
        InterruptMode::AnyEdge => 0x01_0100,
    }
}

/// # Panics
///
/// Panics if the bits are a mode that does not exist.
pub fn interrupt_mode(registers: &impl Registers<Gpio>, pin: Pin) -> InterruptMode {
    let bits = registers.read(pin.port().interrupt_level()) >> pin.index() & INTERRUPT_MODE_MASK;
    [
        InterruptMode::LowLevel,
        InterruptMode::HighLevel,
        InterruptMode::RisingEdge,
        InterruptMode::FallingEdge,
        InterruptMode::AnyEdge,
    ]
    .into_iter()
    .find(|mode| interrupt_mode_bits(*mode) == bits)
    .unwrap_or_else(|| panic!("unknown interrupt mode {bits:#x}"))
}

pub fn set_interrupt_mode(registers: &impl Registers<Gpio>, pin: Pin, mode: InterruptMode) {
    let register = pin.port().interrupt_level();
    let mask = INTERRUPT_MODE_MASK << pin.index();
    let bits = interrupt_mode_bits(mode) << pin.index();
    registers.modify(register, FieldSet::new(mask, bits));
    registers.read(register);
}
