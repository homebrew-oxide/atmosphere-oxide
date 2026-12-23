// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_util::Timer;

/// A limit for a loop that polls something.
///
/// The loop gets one more try after the time is over, so being interrupted for
/// long does not cause a false timeout.
pub(crate) struct Timeout {
    start_us: u32,
    duration_us: u32,
    is_over: bool,
}

impl Timeout {
    pub fn new(timer: &impl Timer, ms: u32) -> Self {
        Self {
            start_us: timer.now_us(),
            duration_us: ms.saturating_mul(1000),
            is_over: false,
        }
    }

    /// Returns whether to try again.
    pub fn update(&mut self, timer: &impl Timer) -> bool {
        if self.is_over {
            return false;
        }
        self.is_over = timer.now_us().wrapping_sub(self.start_us) > self.duration_us;
        true
    }
}
