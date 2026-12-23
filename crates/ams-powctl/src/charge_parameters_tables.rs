// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use crate::charge_parameters::{ChargeParameters, ChargeParametersRule, Limits, UnknownParameterX};
use crate::{BatteryTemperatureLevel, PowerState};

const ALL_STATES: &[PowerState] = &[
    PowerState::FullAwake,
    PowerState::MinimumAwake,
    PowerState::SleepCharge,
    PowerState::SleepDischarge,
    PowerState::ShutdownChargeMain,
];

const NOT_AWAKE_CHARGE: &[PowerState] = &[PowerState::SleepCharge, PowerState::ShutdownChargeMain];

const MIN: i32 = i32::MIN;
const MAX: i32 = i32::MAX;
const F_MIN: f32 = f32::MIN;
const F_MAX: f32 = f32::MAX;

/// Temperature, average cell voltage, battery done current, unknown, fuel gauge percentage, power
/// states, whether to check the battery current, whether to reinitialize the charger, voltage limit,
/// fast charge current limit, compensation and clamp.
macro_rules! rules {
    ($(
        $level:ident, $min_cell:tt..$max_cell:tt, $min_done:tt..$max_done:tt, $min_14:tt..$max_14:tt,
        $min_gauge:tt..$max_gauge:tt, $states:ident, $check:literal, $reinitialize:literal,
        $voltage:literal, $current:literal, $compensation:literal, $clamp:literal;
    )+) => {
        &[$(ChargeParametersRule {
            temperature_level: BatteryTemperatureLevel::$level,
            average_v_cell: Limits { min: $min_cell, max: $max_cell },
            battery_done_current: Limits { min: $min_done, max: $max_done },
            unknown_14: Limits { min: $min_14, max: $max_14 },
            voltage_fuel_gauge_percentage: Limits { min: $min_gauge, max: $max_gauge },
            acceptable_power_states: $states,
            check_battery_current: $check,
            reinitialize_charger: $reinitialize,
            charge_voltage_limit: $voltage,
            fast_charge_current_limit: $current,
            battery_compensation: $compensation,
            voltage_clamp: $clamp,
        }),+]
    };
}

pub(crate) static VERSION_0: ChargeParameters = ChargeParameters {
    temp_min: 4,
    temp_low: 17,
    temp_high: 51,
    temp_max: 60,
    low_voltage_fast_charge_current_limit: 512,
    default_charge_voltage_limit: 4208,
    unknown_x_table: &[],
    unknown_28: 95.0,
    unknown_30: 99.0,
    rules: rules! {
        TooLow, MIN..3320, MIN..MAX, F_MIN..3.0, F_MIN..F_MAX, ALL_STATES, false, false, 4208, 512, 0, 0;
        TooLow, 3320..MAX, MIN..MAX, 3.0..F_MAX, F_MIN..F_MAX, ALL_STATES, false, false, 4208, 768, 0, 0;
        Low, MIN..3320, MIN..MAX, F_MIN..3.0, F_MIN..F_MAX, ALL_STATES, false, true, 4208, 512, 0, 0;
        Low, 3320..MAX, MIN..MAX, 3.0..F_MAX, F_MIN..F_MAX, ALL_STATES, false, true, 4208, 768, 0, 0;
        Medium, MIN..3320, MIN..MAX, F_MIN..3.0, F_MIN..F_MAX, ALL_STATES, false, true, 4208, 512, 0, 0;
        Medium, 3320..MAX, MIN..MAX, 3.0..F_MAX, F_MIN..F_MAX, ALL_STATES, false, true, 4208, 2048, 0, 0;
        High, MIN..3320, MIN..MAX, F_MIN..3.0, F_MIN..F_MAX, ALL_STATES, false, true, 3952, 512, 0, 0;
        High, 3320..4050, MIN..MAX, 3.0..F_MAX, F_MIN..F_MAX, ALL_STATES, false, true, 3952, 2048, 0, 0;
        High, 4050..MAX, MIN..MAX, 3.0..F_MAX, F_MIN..F_MAX, ALL_STATES, false, false, 4208, 2048, 0, 0;
        TooHigh, MIN..3320, MIN..MAX, F_MIN..3.0, F_MIN..F_MAX, ALL_STATES, false, false, 3952, 512, 0, 0;
        TooHigh, 3320..4050, MIN..MAX, 3.0..F_MAX, F_MIN..F_MAX, ALL_STATES, false, false, 3952, 2048, 0, 0;
        TooHigh, 4050..MAX, MIN..MAX, 3.0..F_MAX, F_MIN..F_MAX, ALL_STATES, false, false, 4208, 2048, 0, 0;
    },
};

pub(crate) static VERSION_1: ChargeParameters = ChargeParameters {
    temp_min: 1,
    temp_low: 19,
    temp_high: 48,
    temp_max: 59,
    low_voltage_fast_charge_current_limit: 1536,
    default_charge_voltage_limit: 4208,
    unknown_x_table: &[],
    unknown_28: 95.0,
    unknown_30: 99.0,
    rules: rules! {
        TooLow, MIN..MAX, MIN..MAX, F_MIN..F_MAX, F_MIN..F_MAX, ALL_STATES, false, false, 4208, 576, 0, 0;
        Low, MIN..MAX, MIN..MAX, F_MIN..F_MAX, F_MIN..F_MAX, ALL_STATES, false, true, 4208, 576, 0, 0;
        Medium, MIN..MAX, MIN..MAX, F_MIN..F_MAX, F_MIN..F_MAX, ALL_STATES, false, true, 4208, 1536, 0, 0;
        High, MIN..3984, MIN..MAX, F_MIN..F_MAX, F_MIN..F_MAX, ALL_STATES, false, true, 3984, 1536, 0, 0;
        High, 3984..MAX, MIN..MAX, F_MIN..F_MAX, F_MIN..F_MAX, ALL_STATES, false, false, 4208, 1536, 0, 0;
        TooHigh, MIN..3984, MIN..MAX, F_MIN..F_MAX, F_MIN..F_MAX, ALL_STATES, false, false, 3984, 1536, 0, 0;
        TooHigh, 3984..MAX, MIN..MAX, F_MIN..F_MAX, F_MIN..F_MAX, ALL_STATES, false, false, 4208, 1536, 0, 0;
    },
};

pub(crate) static VERSION_2: ChargeParameters = ChargeParameters {
    temp_min: 1,
    temp_low: 19,
    temp_high: 48,
    temp_max: 59,
    low_voltage_fast_charge_current_limit: 1664,
    default_charge_voltage_limit: 4320,
    unknown_x_table: UNKNOWN_X,
    unknown_28: 95.0,
    unknown_30: 100.4,
    rules: rules! {
        TooLow, MIN..MAX, MIN..MAX, F_MIN..F_MAX, F_MIN..F_MAX, ALL_STATES, false, false, 4320, 640, 0, 0;
        Low, MIN..MAX, MIN..MAX, F_MIN..F_MAX, F_MIN..F_MAX, ALL_STATES, false, true, 4320, 640, 0, 0;
        Medium, MIN..MAX, MIN..MAX, F_MIN..F_MAX, F_MIN..F_MAX, ALL_STATES, false, true, 4320, 1664, 0, 0;
        High, MIN..4080, MIN..MAX, F_MIN..F_MAX, F_MIN..F_MAX, ALL_STATES, false, true, 4080, 1664, 0, 0;
        High, 4080..MAX, MIN..MAX, F_MIN..F_MAX, F_MIN..F_MAX, ALL_STATES, false, false, 4320, 1664, 0, 0;
        TooHigh, MIN..4080, MIN..MAX, F_MIN..F_MAX, F_MIN..F_MAX, ALL_STATES, false, false, 4080, 1664, 0, 0;
        TooHigh, 4080..MAX, MIN..MAX, F_MIN..F_MAX, F_MIN..F_MAX, ALL_STATES, false, false, 4320, 1664, 0, 0;
    },
};

pub(crate) static VERSION_0_FOR_AULA: ChargeParameters = ChargeParameters {
    temp_min: 4,
    temp_low: 17,
    temp_high: 51,
    temp_max: 60,
    low_voltage_fast_charge_current_limit: 512,
    default_charge_voltage_limit: 4208,
    unknown_x_table: &[],
    unknown_28: 95.0,
    unknown_30: 99.0,
    rules: rules! {
        TooLow, MIN..MAX, MIN..MAX, F_MIN..F_MAX, F_MIN..F_MAX, ALL_STATES, false, false, 4208, 768, 0, 0;
        Low, MIN..MAX, MIN..MAX, F_MIN..F_MAX, F_MIN..F_MAX, ALL_STATES, false, true, 4208, 768, 0, 0;
        Medium, MIN..MAX, 2049..MAX, F_MIN..F_MAX, F_MIN..23.0, NOT_AWAKE_CHARGE, true, true, 4000, 3072, 40, 112;
        Medium, MIN..MAX, MIN..MAX, F_MIN..F_MAX, F_MIN..F_MAX, ALL_STATES, false, true, 4208, 2048, 0, 0;
        High, MIN..4050, MIN..MAX, F_MIN..F_MAX, F_MIN..F_MAX, ALL_STATES, false, true, 3952, 2048, 0, 0;
        High, 4050..MAX, MIN..MAX, F_MIN..F_MAX, F_MIN..F_MAX, ALL_STATES, false, false, 4208, 2048, 0, 0;
        TooHigh, MIN..4050, MIN..MAX, F_MIN..F_MAX, F_MIN..F_MAX, ALL_STATES, false, false, 3952, 2048, 0, 0;
        TooHigh, 4050..MAX, MIN..MAX, F_MIN..F_MAX, F_MIN..F_MAX, ALL_STATES, false, false, 4208, 2048, 0, 0;
    },
};

const fn unknown_x(
    unknown_00: i32,
    unknown_04: i32,
    unknown_08: f64,
    unknown_10: f64,
) -> UnknownParameterX {
    UnknownParameterX {
        unknown_00,
        unknown_04,
        unknown_08,
        unknown_10,
    }
}

#[doc(alias = "UnknownXTableForBatteryVersion2")]
const UNKNOWN_X: &[UnknownParameterX] = &[
    unknown_x(20000, 4320, 95.0, 100.4),
    unknown_x(30000, 4304, 94.0, 99.7),
    unknown_x(40000, 4288, 93.0, 98.4),
    unknown_x(50000, 4272, 92.0, 97.0),
    unknown_x(60000, 4256, 90.0, 95.7),
    unknown_x(80000, 4240, 89.0, 94.2),
    unknown_x(100000, 4224, 88.0, 93.0),
    unknown_x(MAX, 4192, 85.0, 90.0),
];
