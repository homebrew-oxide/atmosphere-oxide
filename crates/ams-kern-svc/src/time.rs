// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Times that processes wait for.

use ams_kern_arch::timer;
use ams_kern_core::scheduler::Timeout;
use ams_svc::Tick;
use ams_util::TimeSpan;

/// The kernel never wakes a thread too early, although the current tick and the
/// last one are not complete.
const EXTRA_TICKS: i64 = 2;

/// Returns until when a thread waits that has asked for a number of nanoseconds.
/// Zero means not to wait, and a negative number to wait without an end.
pub fn timeout(nanoseconds: i64) -> Timeout {
    if nanoseconds <= 0 {
        return Timeout::from_ticks(nanoseconds);
    }
    let ticks = Tick::from(TimeSpan::from_nanos(nanoseconds)).0;
    let end = timer::tick().saturating_add(ticks);
    Timeout::At(end.saturating_add(EXTRA_TICKS))
}
