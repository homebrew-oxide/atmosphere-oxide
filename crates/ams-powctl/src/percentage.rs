// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! How the charge of the battery is shown.

#[doc(alias = "MinRawDefaultPercentage")]
pub const MIN_RAW_DEFAULT_PERCENTAGE: f64 = 3.0;
#[doc(alias = "MaxRawDefaultPercentage")]
pub const MAX_RAW_DEFAULT_PERCENTAGE: f64 = 99.0;
#[doc(alias = "MinRawThresholdPercentage")]
pub const MIN_RAW_THRESHOLD_PERCENTAGE: f64 = 11.0;

#[doc(alias = "MinDisplayPercentage")]
pub const MIN_DISPLAY_PERCENTAGE: i32 = 1;
#[doc(alias = "MaxDisplayPercentage")]
pub const MAX_DISPLAY_PERCENTAGE: i32 = 100;

/// Converts what the fuel gauge says to what the user sees.
#[doc(alias = "ConvertBatteryChargePercentage")]
pub fn display_percentage(raw_percentage: f64) -> i32 {
    display_percentage_between(
        raw_percentage,
        MIN_RAW_DEFAULT_PERCENTAGE,
        MAX_RAW_DEFAULT_PERCENTAGE,
    )
}

/// Converts what the fuel gauge says for a battery that is empty at `min` and full at `max`.
#[doc(alias = "ConvertBatteryChargePercentage")]
pub fn display_percentage_between(raw_percentage: f64, min: f64, max: f64) -> i32 {
    let (min, max) = with_margins(min, max);
    const BASE: f64 = 2.0;
    let range = f64::from(MAX_DISPLAY_PERCENTAGE) - BASE;
    let percentage = BASE + range * (raw_percentage - min) / (max - min);
    (percentage as i32).clamp(MIN_DISPLAY_PERCENTAGE, MAX_DISPLAY_PERCENTAGE)
}

#[doc(alias = "CalculateMarginatedRawPercentage")]
fn with_margins(min: f64, max: f64) -> (f64, f64) {
    const MIN_MARGIN: f64 = 0.93359375;
    const MAX_MARGIN: f64 = -0.83593750;
    let min = min.clamp(MIN_RAW_DEFAULT_PERCENTAGE, MIN_RAW_THRESHOLD_PERCENTAGE);
    let factor = (max - min) / (MAX_RAW_DEFAULT_PERCENTAGE - MIN_RAW_DEFAULT_PERCENTAGE);
    (min + MIN_MARGIN * factor, max + MAX_MARGIN * factor)
}
