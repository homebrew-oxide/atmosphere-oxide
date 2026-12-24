// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A clock that only moves when a test moves it, or when the kernel waits for it
//! without letting another thread run.

use std::sync::atomic::AtomicI64;
use std::sync::atomic::Ordering::SeqCst;

static NOW: AtomicI64 = AtomicI64::new(1);
static DEADLINE: AtomicI64 = AtomicI64::new(i64::MAX);

pub fn tick() -> i64 {
    NOW.load(SeqCst)
}

pub fn spin(ticks: i64) {
    NOW.fetch_add(ticks, SeqCst);
}

pub fn initialize() {
    clear_deadline();
}

pub fn finalize() {
    clear_deadline();
}

pub fn set_deadline(tick: i64) {
    DEADLINE.store(tick, SeqCst);
}

pub fn clear_deadline() {
    DEADLINE.store(i64::MAX, SeqCst);
}

/// Moves the clock forward. Returns whether the timer causes an interrupt now.
pub fn advance_to(tick: i64) -> bool {
    NOW.fetch_max(tick, SeqCst);
    is_due()
}

pub fn is_due() -> bool {
    DEADLINE.load(SeqCst) <= tick()
}

/// Returns the tick of the next interrupt.
pub fn deadline() -> Option<i64> {
    Some(DEADLINE.load(SeqCst)).filter(|&tick| tick != i64::MAX)
}
