// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Registers of the Tegra X1.
//!
//! Every module describes one [`Block`](ams_reg::Block) with its registers and
//! their fields. Use them with an implementation of
//! [`Registers`](ams_reg::Registers). Names are the ones from upstream without
//! the prefix of the block. Upstream shares a field between registers with the
//! same layout, so the name of a field does not always start with the name of
//! the register.

#![no_std]
#![forbid(unsafe_code)]

use ams_reg::values;

pub mod ahb_arbc;
pub mod apb_misc;
pub mod avp_cache;
pub mod clkrst;
pub mod emc;
pub mod evp;
pub mod flow_ctlr;
pub mod gpio;
pub mod i2c;
pub mod i2s;
pub mod ictlr;
pub mod mc;
pub mod mipi_cal;
pub mod mselect;
pub mod pg_up;
pub mod pinmux;
pub mod pmc;
pub mod pwm;
pub mod sb;
pub mod sysctr0;
pub mod timer;

values! {
    /// A bit that turns something on.
    pub enum Switch { Disable, Enable }

    /// A bit that turns something off.
    pub enum InvertedSwitch { Enable, Disable }

    /// A bit that is set if something is enabled.
    pub enum State { Disabled, Enabled }

    /// A bit that is set if something is disabled.
    pub enum InvertedState { Enabled, Disabled }

    pub enum Power { Off, On }

    pub enum Flag { Unset, Set }
}
