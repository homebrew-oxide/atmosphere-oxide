// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The rules for charging. The numbers are from upstream's code.

use ams_powctl::{
    BatteryTemperatureLevel, ChargeArbiter, ChargeParameters, PowerState, display_percentage,
    display_percentage_between,
};
use ams_smc::HardwareType;

#[test]
fn every_battery_has_its_parameters() {
    let expected = [
        (0, [4, 17, 51, 60], 512, 4208),
        (1, [1, 19, 48, 59], 1536, 4208),
        (2, [1, 19, 48, 59], 1664, 4320),
        (3, [4, 17, 51, 60], 512, 4208),
    ];
    for hardware_type in [HardwareType::ICOSA, HardwareType::AULA] {
        for (version, temperatures, current, voltage) in expected {
            let parameters = ChargeParameters::for_battery(version, hardware_type);
            let limits = [
                parameters.temp_min,
                parameters.temp_low,
                parameters.temp_high,
                parameters.temp_max,
            ];
            assert_eq!(limits, temperatures);
            assert_eq!(parameters.low_voltage_fast_charge_current_limit, current);
            assert_eq!(parameters.default_charge_voltage_limit, voltage);
        }
    }
    let icosa = ChargeParameters::for_battery(0, HardwareType::ICOSA);
    assert_ne!(icosa, ChargeParameters::for_battery(0, HardwareType::AULA));
}

#[test]
fn the_state_of_the_battery_selects_the_rule() {
    let parameters = ChargeParameters::for_battery(2, HardwareType::IOWA);
    let mut arbiter = ChargeArbiter::new(parameters.rules, 4320);
    assert_eq!(arbiter.charge_voltage_limit(), 4320);
    let selected = |arbiter: &ChargeArbiter<'_>| {
        let rule = arbiter.selected_rule().unwrap();
        (rule.charge_voltage_limit, rule.fast_charge_current_limit)
    };
    assert_eq!(selected(&arbiter), (4320, 1664));
    arbiter.set_battery_temperature_level(BatteryTemperatureLevel::Low);
    assert_eq!(selected(&arbiter), (4320, 640));
    arbiter.set_battery_temperature_level(BatteryTemperatureLevel::High);
    arbiter.set_battery_average_v_cell(4079);
    assert_eq!(selected(&arbiter), (4080, 1664));
    arbiter.set_battery_average_v_cell(4080);
    assert_eq!(selected(&arbiter), (4320, 1664));
}

#[test]
fn a_rule_that_watched_the_current_is_not_selected_again() {
    let parameters = ChargeParameters::for_battery(0, HardwareType::AULA);
    let mut arbiter = ChargeArbiter::new(parameters.rules, 4208);
    let selected = |arbiter: &ChargeArbiter<'_>| {
        let rule = arbiter.selected_rule().unwrap();
        (rule.charge_voltage_limit, rule.fast_charge_current_limit)
    };
    arbiter.set_power_state(PowerState::SleepCharge);
    assert_eq!(selected(&arbiter), (4208, 2048));
    arbiter.set_battery_voltage_fuel_gauge_percentage(22.9);
    assert_eq!(selected(&arbiter), (4000, 3072));
    assert!(!arbiter.is_battery_done_current_acceptable(2048));
    assert!(arbiter.is_battery_done_current_acceptable(2049));
    arbiter.set_battery_done_current(2049);
    assert_eq!(selected(&arbiter), (4000, 3072));
    arbiter.set_battery_done_current(2048);
    assert_eq!(selected(&arbiter), (4208, 2048));
    arbiter.set_battery_voltage_fuel_gauge_percentage(10.0);
    assert_eq!(selected(&arbiter), (4208, 2048));
}

#[test]
fn the_shown_charge_is_between_1_and_100() {
    let shown = [
        (-20.0, 1),
        (3.0, 1),
        (50.0, 49),
        (97.0, 98),
        (98.2, 100),
        (120.0, 100),
    ];
    for (raw, expected) in shown {
        assert_eq!(display_percentage(raw), expected, "{raw}");
    }
    assert_eq!(display_percentage_between(50.0, 7.5, 97.0), 48);
    assert_eq!(display_percentage_between(50.0, 20.0, 90.0), 50);
}
