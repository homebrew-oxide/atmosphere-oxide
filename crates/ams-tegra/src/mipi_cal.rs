// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The calibration of the MIPI pads.
//!
//! Upstream's names have a `MIPI_CAL_` prefix.

use ams_reg::registers;

registers! {
    /// The calibration of the MIPI pads.
    pub block MipiCal: 0x100;

    MIPI_CAL_CTRL = 0x000;
    CIL_MIPI_CAL_STATUS = 0x008;
    CILA_MIPI_CAL_CONFIG = 0x014;
    CILB_MIPI_CAL_CONFIG = 0x018;
    CILC_MIPI_CAL_CONFIG = 0x01C;
    CILD_MIPI_CAL_CONFIG = 0x020;
    CILE_MIPI_CAL_CONFIG = 0x024;
    CILF_MIPI_CAL_CONFIG = 0x028;
    DSIA_MIPI_CAL_CONFIG = 0x038;
    DSIB_MIPI_CAL_CONFIG = 0x03C;
    DSIC_MIPI_CAL_CONFIG = 0x040;
    DSID_MIPI_CAL_CONFIG = 0x044;
    MIPI_BIAS_PAD_CFG0 = 0x058;
    MIPI_BIAS_PAD_CFG1 = 0x05C;
    MIPI_BIAS_PAD_CFG2 = 0x060;
    DSIA_MIPI_CAL_CONFIG_2 = 0x064;
    DSIB_MIPI_CAL_CONFIG_2 = 0x068;
    DSIC_MIPI_CAL_CONFIG_2 = 0x070;
    DSID_MIPI_CAL_CONFIG_2 = 0x074;
}
