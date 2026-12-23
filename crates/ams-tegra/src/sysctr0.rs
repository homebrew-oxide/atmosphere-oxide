// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The system counter.
//!
//! Upstream's names have a `SYSCTR0_` prefix.

use ams_reg::{fields, registers};

use crate::Switch;

registers! {
    /// The system counter.
    pub block Sysctr0: 0x1000;

    CNTCR = 0x000;
    CNTCV0 = 0x008;
    CNTCV1 = 0x00C;
    CNTFID0 = 0x020;
    CNTFID1 = 0x024;

    COUNTERID4 = 0xFD0;
    COUNTERID5 = 0xFD4;
    COUNTERID6 = 0xFD8;
    COUNTERID7 = 0xFDC;
    COUNTERID0 = 0xFE0;
    COUNTERID1 = 0xFE4;
    COUNTERID2 = 0xFE8;
    COUNTERID3 = 0xFEC;
    COUNTERID8 = 0xFF0;
    COUNTERID9 = 0xFF4;
    COUNTERID10 = 0xFF8;
    COUNTERID11 = 0xFFC;
}

fields! {
    Sysctr0:

    CNTCR_EN: Switch = 0;
    CNTCR_HDBG: Switch = 1;
}
