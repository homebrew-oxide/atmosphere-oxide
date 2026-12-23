// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_results::{Result, spl};

/// Turns the first register after a call into a result. The errors have the same numbers in both.
#[doc(alias = "ConvertResult")]
pub fn check(register: u64) -> Result {
    match register as u32 {
        0 => Ok(()),
        error @ 1..=99 => Err(spl::MODULE.error(error as u16)),
        _ => Err(spl::UNEXPECTED_SECURE_MONITOR_RESULT),
    }
}
