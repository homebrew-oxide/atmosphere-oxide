// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Drivers for the parts of the Tegra X1 that the boot programs use.
//!
//! The secure monitor uses them on the application cores, and the boot programs
//! on the ARMv4T boot processor. So nothing here needs atomics or a certain
//! instruction set.
//!
//! Each driver owns its register block. A program makes the blocks once, which
//! is where it proves that nobody else uses them.

#![no_std]
#![deny(unsafe_code)]

#[cfg(test)]
extern crate std;

pub mod actmon;
pub mod avp_cache;
pub mod charger;
pub mod clkrst;
#[allow(unsafe_code)]
mod dma;
pub mod flow;
pub mod fuse;
pub mod gic;
pub mod gpio;
pub mod i2c;
pub mod log;
pub mod pinmux;
pub mod pmc;
pub mod pmic;
pub mod rtc;
mod timer;
pub mod tsec;
pub mod uart;

pub use dma::{DmaMemory, IdentityMemory};
pub use timer::{SystemTimer, Watchdog};
