// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The tag that tells the processors apart.
//!
//! Upstream's names have a `PG_UP_` prefix.

use ams_reg::registers;

pub const PHYSICAL_ADDRESS: usize = 0x60000000;

registers! {
    /// The tag that tells the processors apart.
    pub block PgUp: 0x1000;

    TAG = 0x000;
}

/// The content of [`TAG`] on the boot processor.
#[doc(alias = "PG_UP_TAG_PID_COP")]
pub const TAG_PID_COP: u32 = 0xAAAAAAAA;
