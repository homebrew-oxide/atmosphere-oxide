// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_smc::HardwareType;

use crate::charge_parameters_tables::{VERSION_0, VERSION_0_FOR_AULA, VERSION_1, VERSION_2};
use crate::{BatteryTemperatureLevel, PowerState};

/// A range that ends before `max`. If `max` is the largest number, it is part of the range.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits<T> {
    pub min: T,
    pub max: T,
}

impl Limits<i32> {
    #[doc(alias = "IsInRange")]
    pub fn contains(&self, value: i32) -> bool {
        self.min <= value && (value < self.max || self.max == i32::MAX)
    }
}

impl Limits<f32> {
    #[doc(alias = "IsInRangeFloat")]
    pub fn contains(&self, value: f32) -> bool {
        self.min <= value && (value < self.max || self.max == f32::MAX && value <= self.max)
    }
}

/// How to charge under some conditions. Voltages are millivolts and currents are milliamperes.
#[derive(Clone, Debug, PartialEq)]
pub struct ChargeParametersRule {
    pub temperature_level: BatteryTemperatureLevel,
    pub average_v_cell: Limits<i32>,
    pub battery_done_current: Limits<i32>,
    pub unknown_14: Limits<f32>,
    pub voltage_fuel_gauge_percentage: Limits<f32>,
    pub acceptable_power_states: &'static [PowerState],
    pub check_battery_current: bool,
    pub reinitialize_charger: bool,
    pub charge_voltage_limit: i32,
    pub fast_charge_current_limit: i32,
    /// In milliohms.
    pub battery_compensation: i32,
    pub voltage_clamp: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct UnknownParameterX {
    pub unknown_00: i32,
    pub unknown_04: i32,
    pub unknown_08: f64,
    pub unknown_10: f64,
}

/// How to charge one kind of battery. Temperatures are degrees Celsius.
#[derive(Debug, PartialEq)]
pub struct ChargeParameters {
    pub temp_min: i32,
    pub temp_low: i32,
    pub temp_high: i32,
    pub temp_max: i32,
    pub low_voltage_fast_charge_current_limit: i32,
    pub default_charge_voltage_limit: i32,
    pub unknown_x_table: &'static [UnknownParameterX],
    pub unknown_28: f64,
    pub unknown_30: f64,
    pub rules: &'static [ChargeParametersRule],
}

impl ChargeParameters {
    /// Returns the parameters for a battery of this version, which is in the calibration data.
    ///
    /// Unknown versions are taken for version 0, which upstream also assumes if it cannot read the
    /// calibration data.
    #[doc(alias = "GetChargeParameters")]
    pub fn for_battery(version: u8, hardware_type: HardwareType) -> &'static Self {
        match version {
            2 => &VERSION_2,
            1 => &VERSION_1,
            _ if hardware_type == HardwareType::AULA => &VERSION_0_FOR_AULA,
            _ => &VERSION_0,
        }
    }
}
