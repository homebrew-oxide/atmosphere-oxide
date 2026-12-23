// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The accesses to a model of the charger. The numbers are from upstream's code.

mod chip;

use std::cell::Cell;

use ams_gpio::{Direction, Pad, Value};
use ams_powctl::{ChargeCurrentState, Charger, ChargerConfiguration, ChargerStatus};
use ams_results::{Result, powctl};
use ams_svc_user::simulation;
use ams_util::TimeSpan;
use chip::Chip;

struct Pin {
    direction: Cell<Direction>,
    value: Cell<Value>,
}

impl Pad for &Pin {
    fn direction(&self) -> Result<Direction> {
        Ok(self.direction.get())
    }

    fn set_direction(&self, direction: Direction) -> Result {
        self.direction.set(direction);
        Ok(())
    }

    fn value(&self) -> Result<Value> {
        Ok(self.value.get())
    }

    fn set_value(&self, value: Value) -> Result {
        self.value.set(value);
        Ok(())
    }
}

/// Runs a test with a charger after its configuration.
fn with_charger(test: impl FnOnce(&Charger<&Chip, &Pin>, &Chip, &Pin)) {
    simulation::run(|| {
        let chip = Chip::new(2, 0xFF, false);
        let pin = Pin {
            direction: Cell::new(Direction::Input),
            value: Cell::new(Value::Low),
        };
        let configuration = [
            (2, 0x01),
            (2, 0x00),
            (3, 0x04),
            (3, 0x00),
            (1, 0xE0),
            (5, 0x81),
            (5, 0x81),
            (1, 0xE0),
        ];
        let open_pin = || {
            assert_eq!(chip.take_writes(), configuration);
            Ok(&pin)
        };
        let charger = Charger::new(&chip, open_pin).unwrap();
        assert_eq!(pin.direction.get(), Direction::Output);
        test(&charger, &chip, &pin);
    });
}

#[test]
fn converts_what_the_chip_says() {
    with_charger(|charger, chip, _| {
        assert_eq!(charger.fast_charge_current_limit(), Ok(512));
        assert_eq!(charger.charge_voltage_limit(), Ok(4112));
        assert_eq!(charger.is_hi_z_enabled(), Ok(false));
        assert_eq!(charger.input_current_limit(), Ok(100));
        assert_eq!(charger.battery_compensation(), Ok(30));
        assert_eq!(charger.voltage_clamp(), Ok(32));
        let states = [
            (0x0F, ChargerStatus::NotCharging),
            (0x1F, ChargerStatus::Charging),
            (0x2F, ChargerStatus::Charging),
            (0x3F, ChargerStatus::ChargeTerminationDone),
        ];
        for (value, expected) in states {
            chip.preset(8, value);
            assert_eq!(charger.charger_status(), Ok(expected));
        }
    });
}

#[test]
fn the_pin_stops_charging() {
    with_charger(|charger, chip, pin| {
        let unknown = charger.set_charge_current_state(ChargeCurrentState::Unknown);
        assert_eq!(unknown, Err(powctl::INVALID_ARGUMENT));
        let states = [
            (ChargeCurrentState::NotCharging, Value::High, None),
            (
                ChargeCurrentState::ChargingForce20Percent,
                Value::Low,
                Some(1),
            ),
            (ChargeCurrentState::Charging, Value::Low, Some(0)),
        ];
        for (state, level, write) in states {
            charger.set_charge_current_state(state).unwrap();
            assert_eq!(pin.value.get(), level);
            let expected: Vec<_> = write.into_iter().map(|value| (2, value)).collect();
            assert_eq!(chip.take_writes(), expected);
            assert_eq!(charger.charge_current_state(), Ok(state));
        }
    });
}

#[test]
fn limits_become_the_closest_ones_of_the_chip() {
    with_charger(|charger, chip, _| {
        let written = |result: Result| {
            result.unwrap();
            chip.take_writes()[0]
        };
        for (limit, value) in [
            (i32::MIN, 0x00),
            (1300, 0x30),
            (4543, 0xF8),
            (i32::MAX, 0xFC),
        ] {
            let write = written(charger.set_fast_charge_current_limit(limit));
            assert_eq!(write, (2, value));
        }
        for (limit, value) in [(0, 0x00), (4208, 0xB0), (4320, 0xCC), (5000, 0xE0)] {
            let write = written(charger.set_charge_voltage_limit(limit));
            assert_eq!(write, (4, value | 0x03));
        }
        assert_eq!(charger.charge_voltage_limit(), Ok(4400));
        for (limit, value) in [(149, 0), (150, 1), (1199, 3), (2999, 6), (3000, 7)] {
            let write = written(charger.set_input_current_limit(limit));
            assert_eq!(write.1 & 7, value);
        }
        assert_eq!(charger.input_current_limit(), Ok(3000));
    });
}

#[test]
fn chooses_what_the_charger_does() {
    with_charger(|charger, chip, _| {
        for (configuration, value) in [
            (ChargerConfiguration::ChargeDisable, 0xC0),
            (ChargerConfiguration::ChargeBattery, 0xD0),
            (ChargerConfiguration::Otg, 0xE0),
        ] {
            charger.set_charger_configuration(configuration).unwrap();
            assert_eq!(chip.take_writes(), [(1, value)]);
        }
    });
}

#[test]
fn the_watchdog_starts_with_the_last_timeout() {
    with_charger(|charger, chip, _| {
        for (seconds, value) in [(0, 0x81), (1, 0x91), (79, 0x91), (80, 0xA1), (160, 0xB1)] {
            charger.set_watchdog_timer_timeout(TimeSpan::from_secs(seconds));
            assert_eq!(chip.take_writes(), []);
            charger.set_watchdog_timer_enabled(true).unwrap();
            assert!(charger.is_watchdog_timer_enabled());
            assert_eq!(chip.take_writes(), [(1, 0xE0), (5, value)]);
            charger.set_watchdog_timer_enabled(false).unwrap();
            assert!(!charger.is_watchdog_timer_enabled());
            assert_eq!(chip.take_writes(), [(5, 0x81)]);
        }

        chip.failing.set(Some(1));
        assert!(charger.set_watchdog_timer_enabled(true).is_err());
        assert!(!charger.is_watchdog_timer_enabled());
    });
}
