// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The physical timer of the current core.

use super::registers::{read_register, write_register};

const ENABLE: u64 = 1 << 0;
const MASK: u64 = 1 << 1;

/// Returns the time since the start in ticks.
#[doc(alias = "GetTick")]
pub fn tick() -> i64 {
    read_register!(cntpct_el0) as i64
}

/// Waits without letting another thread run.
pub fn spin(ticks: i64) {
    let end = tick() + ticks;
    while tick() < end {
        core::hint::spin_loop();
    }
}

fn control(value: u64) {
    // SAFETY: The timer only causes an interrupt.
    unsafe { write_register!(cntp_ctl_el0, value) };
}

fn compare(tick: u64) {
    // SAFETY: As above.
    unsafe { write_register!(cntp_cval_el0, tick) };
}

/// Prepares the timer of the current core. Processes can read the time then.
#[doc(alias = "InitializeGlobalTimer")]
pub fn initialize() {
    const EL0PCTEN: u64 = 1;
    // SAFETY: This only gives processes access to the counter.
    unsafe { write_register!(cntkctl_el1, EL0PCTEN) };
    control(0);
    compare(u64::MAX);
    control(ENABLE | MASK);
}

#[doc(alias = "StopTimer")]
pub fn finalize() {
    compare(u64::MAX);
    control(0);
}

/// Causes an interrupt on this core at `tick`, or at once if that is over.
#[doc(alias = "SetCompareValue")]
pub fn set_deadline(tick: i64) {
    compare(tick as u64);
    control(ENABLE);
}

/// Causes no interrupt until the next call of [`set_deadline`].
#[doc(alias = "DisableInterrupt")]
pub fn clear_deadline() {
    control(ENABLE | MASK);
}
