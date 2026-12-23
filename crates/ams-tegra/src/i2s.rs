// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The five I2S controllers.
//!
//! Upstream uses the same names.

use ams_reg::{fields, registers};

use crate::Switch;

pub const PHYSICAL_ADDRESS: usize = 0x702D1000;

registers! {
    /// The five I2S controllers.
    pub block I2s: 0x500;

    I2S0_I2S_CG = 0x088;
    I2S0_I2S_CTRL = 0x0A0;
    I2S1_I2S_CG = 0x188;
    I2S1_I2S_CTRL = 0x1A0;
    I2S2_I2S_CG = 0x288;
    I2S2_I2S_CTRL = 0x2A0;
    I2S3_I2S_CG = 0x388;
    I2S3_I2S_CTRL = 0x3A0;
    I2S4_I2S_CG = 0x488;
    I2S4_I2S_CTRL = 0x4A0;
}

fields! {
    I2s:

    I2S_I2S_CG_SLCG_ENABLE: bool = 0;

    I2S_I2S_CTRL_MASTER: Switch = 10;
}
