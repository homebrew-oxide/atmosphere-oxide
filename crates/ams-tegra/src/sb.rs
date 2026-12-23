// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The secure boot registers.
//!
//! Upstream's names have a `SB_` prefix.

use ams_reg::{fields, registers};

use crate::{InvertedSwitch, Switch};

registers! {
    /// The secure boot registers.
    pub block Sb: 0x1000;

    CSR = 0x200;
    PFCFG = 0x208;
    AA64_RESET_LOW = 0x230;
    AA64_RESET_HIGH = 0x234;
}

fields! {
    Sb:

    CSR_SECURE_BOOT_FLAG: Switch = 0;
    CSR_NS_RST_VEC_WR_DIS: InvertedSwitch = 1;
    CSR_PIROM_DISABLE: InvertedSwitch = 4;
    CSR_HANG: Switch = 6;
    CSR_SWDM_ENABLE: Switch = 7;
    CSR_SWDM_FAIL_COUNT = 8, 4;
    CSR_COT_FAIL_COUNT = 12, 4;

    PFCFG_SPNIDEN: Switch = 0;
    PFCFG_SPIDEN: Switch = 1;
    PFCFG_NIDEN: Switch = 2;
    PFCFG_DBGEN: Switch = 3;
}
