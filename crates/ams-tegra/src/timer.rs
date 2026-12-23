// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The timers and watchdogs.
//!
//! Upstream's names have a `TIMER_` prefix, except for `TIMERUS_USEC_CFG`.

use ams_reg::{fields, registers};

use crate::Switch;

registers! {
    /// The timers and watchdogs.
    pub block Timer: 0x400;

    TIMERUS_USEC_CFG = 0x014;
    SHARED_TIMER_SECURE_CFG = 0x1A4;
}

fields! {
    Timer:

    USEC_CFG_USEC_DIVISOR = 0, 8;
    USEC_CFG_USEC_DIVIDEND = 8, 8;

    SHARED_TIMER_SECURE_CFG_TMR5: Switch = 5;
    SHARED_TIMER_SECURE_CFG_TMR6: Switch = 6;
    SHARED_TIMER_SECURE_CFG_TMR7: Switch = 7;
    SHARED_TIMER_SECURE_CFG_TMR8: Switch = 8;

    SHARED_TIMER_SECURE_CFG_WDT0: Switch = 12;
    SHARED_TIMER_SECURE_CFG_WDT1: Switch = 13;
    SHARED_TIMER_SECURE_CFG_WDT2: Switch = 14;
    SHARED_TIMER_SECURE_CFG_WDT3: Switch = 15;
}
