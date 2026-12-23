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
        // The first microsecond can be almost over, so it does not count.
        while self.now_us().wrapping_sub(start) <= us {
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

#[cfg(test)]
mod tests {
    use core::cell::Cell;

    use super::Timer;

    struct Ticks(Cell<u32>);

    impl Timer for Ticks {
        fn now_us(&self) -> u32 {
            self.0.replace(self.0.get().wrapping_add(1))
        }
    }

    #[test]
    fn waits_are_never_too_short() {
        for us in [0, 1, 10] {
            let start = u32::MAX - 5;
            let timer = Ticks(Cell::new(start));
            timer.wait_us(us);
            // The last value that the wait saw.
            let end = timer.0.get().wrapping_sub(1);
            assert_eq!(end.wrapping_sub(start), us + 1);
        }
    }
}
