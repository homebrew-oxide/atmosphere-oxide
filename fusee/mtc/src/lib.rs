// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Trains the memory of the console, so that it can run at its full speed.
//!
//! After its start, for which there is `ams-fusee-sdram`, the memory runs at 204
//! MHz. For more, the memory controller has to find out how long signals take on
//! this console. It sends test patterns for that, while it runs at the new speed
//! for a moment. The module for each SoC does this and then changes the speed.

#![no_std]
#![forbid(unsafe_code)]

mod clock_tree;
mod controller;
pub mod erista;
pub mod mariko;
#[cfg(test)]
mod mock;
mod registers;
mod tables;
mod training;

use core::fmt;

use ams_reg::Registers;
use ams_tegra::clkrst::ClkRst;
use ams_tegra::emc::Emc;
use ams_tegra::mc::Mc;
use ams_util::Timer;

/// The devices that take part in the training.
pub trait TrainingHardware: Timer {
    type Emc: Registers<Emc>;

    fn clk_rst(&self) -> &impl Registers<ClkRst>;
    fn mc(&self) -> &impl Registers<Mc>;
    /// The registers that write to both channels.
    fn emc(&self) -> &Self::Emc;
    /// The registers of channel 0 or 1.
    fn emc_channel(&self, channel: usize) -> &Self::Emc;
}

/// Why the training did not start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// There is no timing for the memory with this number.
    UnknownMemory(u32),
    /// The memory is not of the type that all timings are for.
    WrongMemoryType,
    /// The PLL of the memory has a divider that does not exist.
    InvalidPllDivider(u32),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownMemory(id) => write!(f, "no memory timing for DRAM id {id}"),
            Self::WrongMemoryType => write!(f, "the memory is not LPDDR4"),
            Self::InvalidPllDivider(divider) => write!(f, "invalid PLL divp {divider}"),
        }
    }
}

impl core::error::Error for Error {}
