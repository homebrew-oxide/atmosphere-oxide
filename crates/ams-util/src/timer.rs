// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

/// A clock that drivers use for delays and timeouts.
///
/// Boot code implements it with the microsecond timer, user processes with the
/// system tick.
pub trait Timer {
    /// Returns a microsecond counter that wraps around.
    #[doc(alias = "GetMicroSeconds")]
    fn now_us(&self) -> u32;

    /// Waits for at least the given time.
    #[doc(alias = "WaitMicroSeconds")]
    fn wait_us(&self, us: u32) {
        let start = self.now_us();
        while self.now_us().wrapping_sub(start) < us {
            core::hint::spin_loop();
        }
    }
}

impl<T: Timer + ?Sized> Timer for &T {
    fn now_us(&self) -> u32 {
        (**self).now_us()
    }

    fn wait_us(&self, us: u32) {
        (**self).wait_us(us);
    }
}
