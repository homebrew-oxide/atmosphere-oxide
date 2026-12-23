// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The bridge between the CPU cluster and the buses.
//!
//! Upstream's names have a `MSELECT_` prefix.

use ams_reg::{fields, registers};

use crate::Switch;

pub const PHYSICAL_ADDRESS: usize = 0x50060000;

registers! {
    /// The bridge between the CPU cluster and the buses.
    pub block Mselect: 0x1000;

    CONFIG = 0x000;
}

fields! {
    Mselect:

    CONFIG_ERR_RESP_EN_SLAVE1: Switch = 24;
    CONFIG_ERR_RESP_EN_SLAVE2: Switch = 25;
    CONFIG_WRAP_TO_INCR_SLAVE0: Switch = 27;
    CONFIG_WRAP_TO_INCR_SLAVE1: Switch = 28;
    CONFIG_WRAP_TO_INCR_SLAVE2: Switch = 29;
    CONFIG_WRAP_TO_INCR_SLAVE3: Switch = 30;
}
