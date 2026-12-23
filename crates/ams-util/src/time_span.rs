// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::ops::{Add, AddAssign, Sub, SubAssign};
use core::time::Duration;

/// A signed time span in nanoseconds, as the kernel and services pass it.
///
/// `core::time::Duration` has no negative values, which some calls use as
/// "forever".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
#[doc(alias = "TimeSpanType")]
pub struct TimeSpan(i64);

macro_rules! units {
    ($($from:ident $get:ident $nanos:expr;)*) => {$(
        pub const fn $from(value: i64) -> Self {
            Self(value * $nanos)
        }

        /// Returns the span in this unit, rounded towards zero.
        pub const fn $get(self) -> i64 {
            self.0 / $nanos
        }
    )*};
}

impl TimeSpan {
    pub const ZERO: Self = Self(0);

    units! {
        from_nanos as_nanos 1;
        from_micros as_micros 1_000;
        from_millis as_millis 1_000_000;
        from_secs as_secs 1_000_000_000;
        from_mins as_mins 60 * 1_000_000_000;
        from_hours as_hours 60 * 60 * 1_000_000_000;
        from_days as_days 24 * 60 * 60 * 1_000_000_000;
    }
}

impl Add for TimeSpan {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        Self(self.0 + other.0)
    }
}

impl AddAssign for TimeSpan {
    fn add_assign(&mut self, other: Self) {
        *self = *self + other;
    }
}

impl Sub for TimeSpan {
    type Output = Self;

    fn sub(self, other: Self) -> Self {
        Self(self.0 - other.0)
    }
}

impl SubAssign for TimeSpan {
    fn sub_assign(&mut self, other: Self) {
        *self = *self - other;
    }
}

/// Saturates for durations of more than 292 years.
impl From<Duration> for TimeSpan {
    fn from(duration: Duration) -> Self {
        Self(i64::try_from(duration.as_nanos()).unwrap_or(i64::MAX))
    }
}

/// Returns `value * numerator / denominator`, rounded up for positive values.
///
/// The product may exceed 64 bits as long as the result does not.
#[doc(alias = "ScaleByConstantFactorUp")]
pub const fn scale_up(value: i64, numerator: i64, denominator: i64) -> i64 {
    let (quot_v, rem_v) = (value / denominator, value % denominator);
    let (quot_n, rem_n) = (numerator / denominator, numerator % denominator);
    let rem = (rem_v * rem_n + (denominator - 1)) / denominator;
    denominator * quot_n * quot_v + quot_v * rem_n + rem_v * quot_n + rem
}
