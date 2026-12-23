// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! One of the six legacy interrupt controllers.
//!
//! Upstream's names have a `ICTLR_` prefix.

use ams_reg::registers;

/// The addresses of the primary to the senary controller.
#[doc(alias = "PRI_ICTLR")]
#[doc(alias = "SEC_ICTLR")]
#[doc(alias = "TRI_ICTLR")]
#[doc(alias = "QUAD_ICTLR")]
#[doc(alias = "PENTA_ICTLR")]
#[doc(alias = "HEXA_ICTLR")]
pub const PHYSICAL_ADDRESSES: [usize; 6] = [
    0x60004000, 0x60004100, 0x60004200, 0x60004300, 0x60004400, 0x60004500,
];

registers! {
    /// One of the six legacy interrupt controllers.
    pub block Ictlr: 0x100;

    COP_IER_CLR = 0x038;
}
