// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The AHB arbitration controller.
//!
//! Upstream's names have a `AHB_` prefix.

use ams_reg::{fields, registers, values};

use crate::{InvertedSwitch, Switch};

pub const PHYSICAL_ADDRESS: usize = 0x6000C000;

registers! {
    /// The AHB arbitration controller.
    pub block AhbArbc: 0x1000;

    ARBITRATION_DISABLE = 0x004;
    ARBITRATION_PRIORITY_CTRL = 0x008;
    MASTER_SWID = 0x018;
    MASTER_SWID_1 = 0x038;
    GIZMO_TZRAM = 0x054;
    ARBITRATION_XBAR_CTRL = 0x0E0;
    AHB_SPARE_REG = 0x110;
}

fields! {
    AhbArbc:

    ARBITRATION_DISABLE_COP: InvertedSwitch = 1;
    ARBITRATION_DISABLE_AHBDMA: InvertedSwitch = 5;
    ARBITRATION_DISABLE_USB: InvertedSwitch = 6;
    ARBITRATION_DISABLE_USB2: InvertedSwitch = 18;

    ARBITRATION_XBAR_CTRL_MEM_INIT_DONE: ArbitrationXbarCtrlMemInitDone = 16;

    AHB_SPARE_REG_CSITE_PADMACRO3_TRIM_SEL = 0, 5;
    AHB_SPARE_REG_OBS_OVERRIDE_EN: Switch = 5;
    AHB_SPARE_REG_APB2JTAG_OVERRIDE_EN: Switch = 6;
    AHB_SPARE_REG_AHB_SPARE_REG = 12, 20;
}

values! {
    pub enum ArbitrationXbarCtrlMemInitDone { NotDone, Done }
}
