// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::ops::{Add, AddAssign, Sub, SubAssign};

use ams_util::{TimeSpan, scale_up};

/// The frequency of the system counter.
pub const TICKS_PER_SECOND: i64 = 19_200_000;

/// A time in ticks of the system counter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct Tick(pub i64);

impl From<TimeSpan> for Tick {
    /// Converts a time and rounds up.
    fn from(time: TimeSpan) -> Self {
        const NANOSECONDS_PER_SECOND: i64 = 1_000_000_000;
        Self(scale_up(
            time.as_nanos(),
            TICKS_PER_SECOND,
            NANOSECONDS_PER_SECOND,
        ))
    }
}

impl AddAssign for Tick {
    fn add_assign(&mut self, other: Self) {
        self.0 += other.0;
    }
}

impl SubAssign for Tick {
    fn sub_assign(&mut self, other: Self) {
        self.0 -= other.0;
    }
}

impl AddAssign<TimeSpan> for Tick {
    fn add_assign(&mut self, other: TimeSpan) {
        *self += Self::from(other);
    }
}

impl SubAssign<TimeSpan> for Tick {
    fn sub_assign(&mut self, other: TimeSpan) {
        *self -= Self::from(other);
    }
}

impl<T> Add<T> for Tick
where
    Self: AddAssign<T>,
{
    type Output = Self;

    fn add(mut self, other: T) -> Self {
        self += other;
        self
    }
}

impl<T> Sub<T> for Tick
where
    Self: SubAssign<T>,
{
    type Output = Self;

    fn sub(mut self, other: T) -> Self {
        self -= other;
        self
    }
}
