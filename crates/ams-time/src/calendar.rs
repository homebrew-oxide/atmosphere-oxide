// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::ops::{Add, AddAssign, Sub, SubAssign};

use ams_util::TimeSpan;
use bytemuck::{Pod, Zeroable};

/// Seconds since the start of 1970 in UTC.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Pod, Zeroable)]
#[repr(transparent)]
pub struct PosixTime(pub i64);

impl Add<TimeSpan> for PosixTime {
    type Output = Self;

    fn add(self, span: TimeSpan) -> Self {
        Self(self.0 + span.as_secs())
    }
}

impl AddAssign<TimeSpan> for PosixTime {
    fn add_assign(&mut self, span: TimeSpan) {
        *self = *self + span;
    }
}

impl Sub<TimeSpan> for PosixTime {
    type Output = Self;

    fn sub(self, span: TimeSpan) -> Self {
        Self(self.0 - span.as_secs())
    }
}

impl SubAssign<TimeSpan> for PosixTime {
    fn sub_assign(&mut self, span: TimeSpan) {
        *self = *self - span;
    }
}

impl Sub for PosixTime {
    type Output = TimeSpan;

    fn sub(self, other: Self) -> TimeSpan {
        TimeSpan::from_secs(self.0 - other.0)
    }
}

/// A date with the time of the day. Later ones are larger.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Pod, Zeroable)]
#[repr(C)]
pub struct CalendarTime {
    pub year: i16,
    /// From 1 on.
    pub month: i8,
    /// From 1 on.
    pub day: i8,
    pub hour: i8,
    pub minute: i8,
    pub second: i8,
    pub reserved: i8,
}

const _: () = assert!(size_of::<CalendarTime>() == 8);

const SECONDS_PER_DAY: i64 = 24 * 60 * 60;

/// The days from the start of the first year to the start of 1970.
const EPOCH_DAYS: i64 = days_before(1970, 1);

/// The days of a year in front of each month, without a leap day.
const DAYS_BEFORE_MONTH: [i64; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];

const fn is_leap_year(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if is_leap_year(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Returns the days from the start of the first year to the start of a month.
const fn days_before(year: i64, month: i64) -> i64 {
    let years = year - 1;
    let leap_day = (month > 2 && is_leap_year(year)) as i64;
    years * 365 + years / 4 - years / 100
        + years / 400
        + DAYS_BEFORE_MONTH[month as usize - 1]
        + leap_day
}

impl CalendarTime {
    /// Returns whether the date exists. This does not check the time of the day.
    #[doc(alias("IsValid", "IsValidDate"))]
    pub fn is_valid_date(&self) -> bool {
        self.year >= 1
            && (1..=12).contains(&self.month)
            && self.day >= 1
            && i64::from(self.day) <= days_in_month(self.year.into(), self.month.into())
    }

    /// Returns the date and time in UTC.
    ///
    /// # Panics
    ///
    /// Panics if the year is not between 1 and 32767.
    #[doc(alias = "ToCalendarTimeInUtc")]
    pub fn from_posix_utc(time: PosixTime) -> Self {
        let days = time.0.div_euclid(SECONDS_PER_DAY) + EPOCH_DAYS;
        let seconds = time.0.rem_euclid(SECONDS_PER_DAY);
        let last_day = days_before(i16::MAX as i64 + 1, 1);
        assert!((0..last_day).contains(&days), "the year is out of range");

        // At least the year, because no year has more days than this.
        let mut year = days / 366 + 1;
        while days_before(year + 1, 1) <= days {
            year += (days - days_before(year + 1, 1)) / 366 + 1;
        }
        let mut month = 12;
        while days_before(year, month) > days {
            month -= 1;
        }
        Self {
            year: year as i16,
            month: month as i8,
            day: (days - days_before(year, month) + 1) as i8,
            hour: (seconds / 3600) as i8,
            minute: (seconds / 60 % 60) as i8,
            second: (seconds % 60) as i8,
            reserved: 0,
        }
    }

    /// Returns the time for a date in UTC.
    ///
    /// # Panics
    ///
    /// Panics if the date or the time of the day does not exist.
    #[doc(alias = "ToPosixTimeFromUtc")]
    pub fn to_posix_utc(self) -> PosixTime {
        assert!(
            self.is_valid_date()
                && (0..24).contains(&self.hour)
                && (0..60).contains(&self.minute)
                && (0..60).contains(&self.second),
            "the time does not exist"
        );
        let days = days_before(self.year.into(), self.month.into()) + i64::from(self.day) - 1;
        let hours = (days - EPOCH_DAYS) * 24 + i64::from(self.hour);
        let minutes = hours * 60 + i64::from(self.minute);
        PosixTime(minutes * 60 + i64::from(self.second))
    }
}

impl Add<TimeSpan> for CalendarTime {
    type Output = Self;

    fn add(self, span: TimeSpan) -> Self {
        Self::from_posix_utc(self.to_posix_utc() + span)
    }
}

impl Sub<TimeSpan> for CalendarTime {
    type Output = Self;

    fn sub(self, span: TimeSpan) -> Self {
        Self::from_posix_utc(self.to_posix_utc() - span)
    }
}

impl Sub for CalendarTime {
    type Output = TimeSpan;

    fn sub(self, other: Self) -> TimeSpan {
        self.to_posix_utc() - other.to_posix_utc()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(year: i16, month: i8, day: i8) -> CalendarTime {
        CalendarTime {
            year,
            month,
            day,
            ..Default::default()
        }
    }

    #[test]
    fn converts_known_times() {
        let known = [
            (0, date(1970, 1, 1)),
            (951_782_400, date(2000, 2, 29)),
            (951_868_800, date(2000, 3, 1)),
            (4_107_542_400, date(2100, 3, 1)),
            (-86_400, date(1969, 12, 31)),
            (-62_135_596_800, date(1, 1, 1)),
        ];
        for (seconds, expected) in known {
            assert_eq!(CalendarTime::from_posix_utc(PosixTime(seconds)), expected);
            assert_eq!(expected.to_posix_utc(), PosixTime(seconds));
        }
        let time = CalendarTime {
            hour: 23,
            minute: 59,
            second: 59,
            ..date(1969, 12, 31)
        };
        assert_eq!(CalendarTime::from_posix_utc(PosixTime(-1)), time);
        assert_eq!(time + TimeSpan::from_secs(1), date(1970, 1, 1));
        assert_eq!(date(1970, 1, 1) - TimeSpan::from_secs(1), time);
        assert_eq!(date(2024, 3, 1) - date(2024, 2, 1), TimeSpan::from_days(29));
    }

    #[test]
    fn months_follow_each_other() {
        let mut days = date(1, 1, 1).to_posix_utc().0 / SECONDS_PER_DAY;
        for year in 1..=i16::MAX {
            for month in 1..=12 {
                let last = days_in_month(year.into(), month.into());
                for day in [1, last] {
                    let time = PosixTime((days + day - 1) * SECONDS_PER_DAY);
                    let expected = date(year, month, day as i8);
                    assert_eq!(CalendarTime::from_posix_utc(time), expected);
                    assert_eq!(expected.to_posix_utc(), time);
                }
                days += last;
            }
        }
    }

    #[test]
    fn knows_which_dates_exist() {
        for (year, month, day) in [(2000, 2, 29), (2024, 2, 29), (2023, 12, 31), (1, 1, 1)] {
            assert!(date(year, month, day).is_valid_date());
        }
        for (year, month, day) in [
            (1900, 2, 29),
            (2023, 2, 29),
            (2023, 4, 31),
            (2023, 13, 1),
            (2023, 0, 1),
            (2023, 1, 0),
            (0, 1, 1),
        ] {
            assert!(!date(year, month, day).is_valid_date());
        }
    }
}
