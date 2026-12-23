// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Starts the memory of the console, which is off after a reset.
//!
//! [`SdramParams`] holds the settings for the installed memory, and
//! [`initialize`] writes them to the memory controllers. It also saves them for
//! the boot ROM, which starts the memory again when the console wakes up.

#![no_std]
#![forbid(unsafe_code)]

mod params;
mod scratch;
mod setup;
mod tables;

use ams_exo_soc::fuse::SocType;
use ams_reg::Registers;
use ams_tegra::ahb_arbc::AhbArbc;
use ams_tegra::apb_misc::ApbMisc;
use ams_tegra::clkrst::ClkRst;
use ams_tegra::emc::Emc;
use ams_tegra::mc::Mc;
use ams_tegra::pmc::Pmc;
use ams_util::Timer;

pub use params::SdramParams;
pub use setup::initialize;

/// The devices that take part in the start of the memory.
pub trait SdramHardware: Timer {
    fn clk_rst(&self) -> &impl Registers<ClkRst>;
    fn pmc(&self) -> &impl Registers<Pmc>;
    fn apb_misc(&self) -> &impl Registers<ApbMisc>;
    fn ahb_arbc(&self) -> &impl Registers<AhbArbc>;
    fn mc(&self) -> &impl Registers<Mc>;
    /// The registers that write to both channels.
    fn emc(&self) -> &impl Registers<Emc>;

    /// Turns the power supply of the memory on.
    #[doc(alias = "EnableVddMemory")]
    fn enable_vdd_memory(&self, soc_type: SocType);
}
