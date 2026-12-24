// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

/// A date and a time without time zone, with a precision of two seconds.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Timestamp(u32);

impl Timestamp {
    /// Used until [`Volume::set_time`](crate::Volume::set_time) sets another
    /// one, because boot programs do not know the time.
    #[doc(alias = "FF_NORTC_YEAR")]
    pub const DEFAULT: Self = Self::new(2019, 1, 1, 0, 0, 0);

    /// # Panics
    ///
    /// Panics if the year is not in 1980 to 2107 or if another value does not
    /// exist in a calendar or on a clock.
    pub const fn new(year: u16, month: u8, day: u8, hour: u8, minute: u8, second: u8) -> Self {
        assert!(year >= 1980 && year <= 2107);
        assert!(month >= 1 && month <= 12 && day >= 1 && day <= 31);
        assert!(hour < 24 && minute < 60 && second < 60);
        Self(
            ((year as u32 - 1980) << 25)
                | ((month as u32) << 21)
                | ((day as u32) << 16)
                | ((hour as u32) << 11)
                | ((minute as u32) << 5)
                | (second as u32 / 2),
        )
    }

    pub(crate) const fn from_raw(raw: u32) -> Self {
        Self(raw)
    }

    /// Returns the value as it is on the medium, with the date in the upper
    /// half.
    pub const fn to_raw(self) -> u32 {
        self.0
    }

    pub const fn year(self) -> u16 {
        (self.0 >> 25) as u16 + 1980
    }

    pub const fn month(self) -> u8 {
        (self.0 >> 21) as u8 & 0xF
    }

    pub const fn day(self) -> u8 {
        (self.0 >> 16) as u8 & 0x1F
    }

    pub const fn hour(self) -> u8 {
        (self.0 >> 11) as u8 & 0x1F
    }

    pub const fn minute(self) -> u8 {
        (self.0 >> 5) as u8 & 0x3F
    }

    pub const fn second(self) -> u8 {
        (self.0 as u8 & 0x1F) * 2
    }
}

impl fmt::Display for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            self.year(),
            self.month(),
            self.day(),
            self.hour(),
            self.minute(),
            self.second()
        )
    }
}

impl fmt::Debug for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}
