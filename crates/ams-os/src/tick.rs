// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The system counter.

use ams_svc::{TICKS_PER_SECOND, Tick};
use ams_util::TimeSpan;

const NANOSECONDS_PER_SECOND: i64 = 1_000_000_000;

/// Returns the current tick.
#[doc(alias = "GetSystemTick")]
#[inline]
pub fn system_tick() -> Tick {
    #[cfg(target_os = "horizon")]
    let tick = nx_sys::counter::system_tick().cast_signed();
    #[cfg(not(target_os = "horizon"))]
    let tick = ams_svc_user::system_tick();
    Tick(tick)
}

/// Returns the current tick after everything before has finished, and before anything after it
/// begins.
#[doc(alias = "GetSystemTickOrdered")]
pub fn system_tick_ordered() -> Tick {
    #[cfg(target_os = "horizon")]
    return ordered_tick();
    #[cfg(not(target_os = "horizon"))]
    system_tick()
}

#[cfg(target_os = "horizon")]
#[allow(unsafe_code)]
fn ordered_tick() -> Tick {
    let tick: i64;
    // SAFETY: User mode can use the barriers and read the counter.
    unsafe {
        core::arch::asm!(
            "dsb ish",
            "isb",
            "mrs {}, cntpct_el0",
            "isb",
            out(reg) tick,
            options(nostack, preserves_flags)
        );
    }
    Tick(tick)
}

/// Returns the frequency of the counter in Hz.
#[doc(alias = "GetSystemTickFrequency")]
pub const fn system_tick_frequency() -> i64 {
    TICKS_PER_SECOND
}

/// Converts a number of ticks to a time. Saturates.
#[doc(alias = "ConvertToTimeSpan")]
pub const fn tick_to_time_span(tick: Tick) -> TimeSpan {
    const MAX_TICK: i64 = i64::MAX / NANOSECONDS_PER_SECOND * TICKS_PER_SECOND;
    let nanoseconds = if tick.0 > MAX_TICK {
        i64::MAX
    } else if tick.0 < -MAX_TICK {
        i64::MIN
    } else {
        let (seconds, rest) = (tick.0 / TICKS_PER_SECOND, tick.0 % TICKS_PER_SECOND);
        seconds * NANOSECONDS_PER_SECOND + rest * NANOSECONDS_PER_SECOND / TICKS_PER_SECOND
    };
    TimeSpan::from_nanos(nanoseconds)
}

/// Converts a time to a number of ticks, and rounds away from zero.
#[doc(alias = "ConvertToTick")]
pub fn time_span_to_tick(time: TimeSpan) -> Tick {
    // The conversion rounds up, which is towards zero for a negative time.
    let nanoseconds = time.as_nanos();
    let Tick(ticks) = TimeSpan::from_nanos(nanoseconds.saturating_abs()).into();
    Tick(ticks * nanoseconds.signum())
}

/// Returns the time since the counter started.
pub(crate) fn uptime() -> TimeSpan {
    tick_to_time_span(system_tick())
}

/// The end of a wait.
#[derive(Clone, Copy, Debug)]
#[doc(alias = "TimeoutHelper")]
pub(crate) struct Deadline(Option<Tick>);

impl Deadline {
    pub fn after(timeout: TimeSpan) -> Self {
        // Zero means "only look", which has to work without the counter.
        if timeout == TimeSpan::ZERO {
            return Self(None);
        }
        let end = system_tick().0.saturating_add(time_span_to_tick(timeout).0);
        Self(Some(Tick(end.saturating_add(1))))
    }

    pub fn has_passed(self) -> bool {
        self.0.is_none_or(|end| system_tick() >= end)
    }

    pub fn time_left(self) -> TimeSpan {
        match self.0 {
            Some(end) => match system_tick() {
                now if now >= end => TimeSpan::ZERO,
                now => tick_to_time_span(end - now),
            },
            None => TimeSpan::ZERO,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_round_away_from_zero() {
        for (nanoseconds, ticks) in [
            (0, 0),
            (1, 1),
            (52, 1),
            (53, 2),
            (NANOSECONDS_PER_SECOND, TICKS_PER_SECOND),
            (NANOSECONDS_PER_SECOND + 1, TICKS_PER_SECOND + 1),
        ] {
            let convert = |nanoseconds| time_span_to_tick(TimeSpan::from_nanos(nanoseconds)).0;
            assert_eq!(convert(nanoseconds), ticks);
            assert_eq!(convert(-nanoseconds), -ticks);
        }
        time_span_to_tick(TimeSpan::from_nanos(i64::MIN));
    }
}
