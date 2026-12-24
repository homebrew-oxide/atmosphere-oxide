// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A core that never loses its power, so it has nothing to remember.

use crate::start::StartArguments;

#[derive(Debug)]
pub struct CoreState(());

impl CoreState {
    pub const EMPTY: Self = Self(());

    /// Does nothing here.
    pub fn save(&mut self) {}

    /// Does nothing here.
    ///
    /// # Safety
    ///
    /// As on the console.
    pub unsafe fn restore(&self) {}

    /// Returns arguments without an entry, because the core never starts again.
    pub fn start_arguments(&self) -> StartArguments {
        StartArguments::new(0, 0, 0)
    }

    /// Calls `turn_off`, which returns here.
    ///
    /// # Safety
    ///
    /// As on the console.
    pub unsafe fn sleep<F: FnOnce()>(&mut self, turn_off: F) {
        turn_off();
    }
}
