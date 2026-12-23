// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Typed device registers and volatile access to them.
//!
//! A [`Block`] names a group of registers, [`Register`] is one of them and
//! [`Field`] is a range of bits. All of them are plain descriptions without
//! access to the hardware. [`Mmio`] ties a block to an address. Making one is
//! the only unsafe step, because everything after it is checked by types.
//!
//! Drivers take any [`Registers`] implementation, so tests can replace the
//! hardware.
//!
//! ```
//! use ams_reg::{Registers, fields, registers, values};
//!
//! registers! {
//!     /// A timer.
//!     pub block Timer: 0x100;
//!     CONTROL = 0x10;
//! }
//! fields! {
//!     Timer:
//!     CONTROL_MODE: Mode = 0;
//!     CONTROL_DIVIDER = 8, 4;
//! }
//! values! {
//!     pub enum Mode { Off, Once, Repeat, Reserved3 }
//! }
//!
//! fn start(timer: &impl Registers<Timer>) {
//!     timer.modify(CONTROL, CONTROL_MODE.value(Mode::Repeat) | CONTROL_DIVIDER.value(3));
//!     while timer.get(CONTROL, CONTROL_MODE) != Mode::Repeat {}
//! }
//! ```

#![no_std]
#![deny(unsafe_code)]

mod field;
#[allow(unsafe_code)]
mod mmio;
mod register;

pub use field::{Field, FieldSet, FieldType};
pub use mmio::Mmio;
pub use register::{Block, Register, RegisterValue, Registers};
