// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use crate::{BatteryTemperatureLevel, ChargeParametersRule, PowerState};

/// Chooses the rule for the state of the battery and of the console.
#[derive(Clone, Debug)]
pub struct ChargeArbiter<'a> {
    rules: &'a [ChargeParametersRule],
    charge_voltage_limit: i32,
    temperature_level: BatteryTemperatureLevel,
    average_v_cell: i32,
    voltage_fuel_gauge_percentage: f32,
    battery_done_current: Option<i32>,
    power_state: PowerState,
    selected_rule: Option<usize>,
    check_battery_done_current: bool,
}

impl<'a> ChargeArbiter<'a> {
    /// Starts with a quarter full battery in a console that is awake.
    pub fn new(rules: &'a [ChargeParametersRule], charge_voltage_limit: i32) -> Self {
        let mut arbiter = Self {
            rules,
            charge_voltage_limit,
            temperature_level: BatteryTemperatureLevel::Medium,
            average_v_cell: 4080,
            voltage_fuel_gauge_percentage: 25.0,
            battery_done_current: None,
            power_state: PowerState::FullAwake,
            selected_rule: None,
            check_battery_done_current: false,
        };
        arbiter.update_selected_rule();
        arbiter
    }

    #[doc(alias = "SetBatteryTemperatureLevel")]
    pub fn set_battery_temperature_level(&mut self, level: BatteryTemperatureLevel) {
        self.temperature_level = level;
        self.update_selected_rule();
    }

    /// Takes millivolts.
    #[doc(alias = "SetBatteryAverageVCell")]
    pub fn set_battery_average_v_cell(&mut self, millivolts: i32) {
        self.average_v_cell = millivolts;
        self.update_selected_rule();
    }

    #[doc(alias = "SetBatteryVoltageFuelGaugePercentage")]
    pub fn set_battery_voltage_fuel_gauge_percentage(&mut self, percentage: f32) {
        self.voltage_fuel_gauge_percentage = percentage;
        self.update_selected_rule();
    }

    /// Takes the current with which the battery was full. The next rule forgets it.
    #[doc(alias = "SetBatteryDoneCurrent")]
    pub fn set_battery_done_current(&mut self, milliamperes: i32) {
        self.battery_done_current = Some(milliamperes);
        self.update_selected_rule();
    }

    #[doc(alias = "SetPowerState")]
    pub fn set_power_state(&mut self, state: PowerState) {
        self.power_state = state;
        self.update_selected_rule();
    }

    #[doc(alias = "GetChargeVoltageLimit")]
    pub fn charge_voltage_limit(&self) -> i32 {
        self.charge_voltage_limit
    }

    /// Returns whether the selected rule allows this current. Without a rule nothing is allowed.
    #[doc(alias = "IsBatteryDoneCurrentAcceptable")]
    pub fn is_battery_done_current_acceptable(&self, milliamperes: i32) -> bool {
        self.selected_rule()
            .is_some_and(|rule| rule.battery_done_current.contains(milliamperes))
    }

    /// Returns `None` if no rule fits.
    #[doc(alias = "GetSelectedRule")]
    pub fn selected_rule(&self) -> Option<&'a ChargeParametersRule> {
        self.selected_rule.map(|index| &self.rules[index])
    }

    fn fits_battery(&self, rule: &ChargeParametersRule) -> bool {
        rule.temperature_level == self.temperature_level
            && rule.average_v_cell.contains(self.average_v_cell)
            && rule
                .voltage_fuel_gauge_percentage
                .contains(self.voltage_fuel_gauge_percentage)
    }

    #[doc(alias = "UpdateSelectedRule")]
    fn update_selected_rule(&mut self) {
        let mut best = None;
        for (index, rule) in self.rules.iter().enumerate() {
            if !self.fits_battery(rule) || !rule.acceptable_power_states.contains(&self.power_state)
            {
                continue;
            }
            let is_done_with = |rule: &ChargeParametersRule| {
                self.battery_done_current
                    .is_some_and(|current| !rule.battery_done_current.contains(current))
            };
            if self.selected_rule == Some(index) {
                if is_done_with(rule) {
                    continue;
                }
            } else {
                if rule.check_battery_current && self.check_battery_done_current {
                    continue;
                }
                let is_done = self.selected_rule().is_some_and(|old| {
                    old.check_battery_current && (!self.fits_battery(old) || is_done_with(old))
                });
                self.battery_done_current = None;
                self.check_battery_done_current |= is_done;
            }
            best = Some(index);
            break;
        }
        self.selected_rule = best;
    }
}
