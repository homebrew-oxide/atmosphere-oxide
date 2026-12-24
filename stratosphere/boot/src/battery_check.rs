// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_common::TargetFirmware;
use ams_gpio::Pad;
use ams_i2c::Device;
use ams_os::{system_tick, target_firmware, thread, tick_to_time_span};
use ams_powctl::{
    Battery, BatteryTemperatureLevel, ChargeArbiter, ChargeCurrentState, ChargeParameters, Charger,
    ChargerConfiguration, ChargerStatus, PowerState, display_percentage,
};
use ams_reg::Registers;
use ams_results::Result;
use ams_spl::BootReason;
use ams_tegra::pinmux::{AUX_CAM_FLASH_EN, AUX_TRISTATE};
use ams_util::TimeSpan;

use crate::pmic::open_pmic;
use crate::{Board, PowerAction, Screen};

/// What the battery needs to start the system, in percent.
#[doc(alias = "BatteryLevelThresholdForBoot")]
const ENOUGH_CHARGE: f32 = 3.0;
#[doc(alias = "BatteryLevelThresholdForFullCharge")]
const FULL_CHARGE: f32 = 99.0;

/// The battery also has enough charge from these voltages on, in millivolts.
#[doc(alias = "BatteryVoltageThresholdConnected")]
const ENOUGH_VOLTAGE_WITH_CHARGER: i32 = 4000;
#[doc(alias = "BatteryVoltageThresholdDisconnected")]
const ENOUGH_VOLTAGE: i32 = 3650;

/// What the battery allows: to start the system, or only to turn the console off or restart it.
type Outcome = core::result::Result<(), PowerAction>;

fn now() -> TimeSpan {
    tick_to_time_span(system_tick())
}

/// Charges the battery until it has enough charge for the system, and shows that on the screen.
///
/// A console that woke up from its sleep to charge ([`BootReason::RtcAlarm2`]) charges until the
/// battery is full, with the screen off, and then turns off again.
///
/// Fails with what to do with the console instead. That is also turning it off if a chip does not
/// answer. The screen can still be on then.
#[doc(alias = "CheckBatteryCharge")]
pub fn check_battery<B: Board>(
    board: &B,
    screen: &mut Screen<'_, B>,
    charger: &Charger<impl Device, impl Pad>,
    battery: &Battery<impl Device>,
    parameters: &ChargeParameters,
    boot_reason: BootReason,
) -> core::result::Result<(), PowerAction> {
    try_check_battery(board, screen, charger, battery, parameters, boot_reason)
        .unwrap_or(Err(PowerAction::ShutDown))
}

fn try_check_battery<B: Board>(
    board: &B,
    screen: &mut Screen<'_, B>,
    charger: &Charger<impl Device, impl Pad>,
    battery: &Battery<impl Device>,
    parameters: &ChargeParameters,
    boot_reason: BootReason,
) -> Result<Outcome> {
    let is_quasi_off = boot_reason == BootReason::RtcAlarm2;

    if !battery.is_present()? {
        return Ok(Err(PowerAction::ShutDown));
    }
    if target_firmware() >= TargetFirmware::V18_0_0 {
        battery.set_i2c_shutdown_enabled(false)?;
    }

    prepare_charger(board, charger, !is_quasi_off)?;
    if charger.input_current_limit()? <= 150 {
        // The console turns off either way.
        let _ = charger.set_charger_configuration(ChargerConfiguration::ChargeDisable);
        return Ok(Err(PowerAction::ShutDown));
    }

    let charge_voltage_limit = if is_quasi_off && !parameters.unknown_x_table.is_empty() {
        charger.charge_voltage_limit()?
    } else {
        parameters.default_charge_voltage_limit
    };
    let mut checker = Checker::new(charger, battery, parameters, charge_voltage_limit)?;
    checker.update_charger()?;

    screen.set_brightness(25);
    let outcome = checker.wait_for_charge(board, screen, boot_reason)?;
    screen.turn_off();
    screen.set_brightness(100);
    Ok(outcome)
}

fn prepare_charger(
    board: &impl Board,
    charger: &Charger<impl Device, impl Pad>,
    set_input_current_limit: bool,
) -> Result {
    board
        .pinmux()
        .clear_bits(AUX_CAM_FLASH_EN, AUX_TRISTATE.mask());
    if set_input_current_limit {
        charger.set_input_current_limit(500)?;
    }
    charger.set_boost_mode_current_limit(500)?;
    charger.set_hi_z_enabled(false)?;
    charger.set_charger_configuration(ChargerConfiguration::ChargeBattery)
}

#[doc(alias = "BatteryChecker")]
struct Checker<'a, C, P, D> {
    charger: &'a Charger<C, P>,
    battery: &'a Battery<D>,
    parameters: &'a ChargeParameters,
    arbiter: ChargeArbiter<'a>,
    charge_current_state: ChargeCurrentState,
    fast_charge_current_limit: i32,
    charge_voltage_limit: i32,
    battery_compensation: i32,
    voltage_clamp: i32,
    /// When the charger was last told something else.
    changed_at: TimeSpan,
}

impl<'a, C: Device, P: Pad, D: Device> Checker<'a, C, P, D> {
    fn new(
        charger: &'a Charger<C, P>,
        battery: &'a Battery<D>,
        parameters: &'a ChargeParameters,
        charge_voltage_limit: i32,
    ) -> Result<Self> {
        Ok(Self {
            charger,
            battery,
            parameters,
            arbiter: ChargeArbiter::new(parameters.rules, charge_voltage_limit),
            charge_current_state: charger.charge_current_state()?,
            fast_charge_current_limit: charger.fast_charge_current_limit()?,
            charge_voltage_limit: charger.charge_voltage_limit()?,
            battery_compensation: charger.battery_compensation()?,
            voltage_clamp: charger.voltage_clamp()?,
            changed_at: now(),
        })
    }

    fn set_charge_current_state(&mut self, state: ChargeCurrentState) -> Result {
        self.charger.set_charge_current_state(state)?;
        self.charge_current_state = state;
        self.changed_at = now();
        Ok(())
    }

    fn set_fast_charge_current_limit(&mut self, limit: i32) -> Result {
        self.charger.set_fast_charge_current_limit(limit)?;
        self.fast_charge_current_limit = limit;
        self.changed_at = now();
        Ok(())
    }

    fn set_charge_voltage_limit(&mut self, limit: i32) -> Result {
        self.charger.set_charge_voltage_limit(limit)?;
        self.charge_voltage_limit = limit;
        self.changed_at = now();
        Ok(())
    }

    fn set_battery_compensation(&mut self, compensation: i32) -> Result {
        self.charger.set_battery_compensation(compensation)?;
        self.battery_compensation = compensation;
        self.changed_at = now();
        Ok(())
    }

    fn set_voltage_clamp(&mut self, clamp: i32) -> Result {
        self.charger.set_voltage_clamp(clamp)?;
        self.voltage_clamp = clamp;
        self.changed_at = now();
        Ok(())
    }

    fn is_charge_terminated(&self) -> Result<bool> {
        Ok(self.charger.charger_status()? == ChargerStatus::ChargeTerminationDone)
    }

    #[doc(alias = "IsChargeDone")]
    fn is_charge_done(&self) -> Result<bool> {
        Ok(self.is_charge_terminated()? && self.arbiter.is_battery_done_current_acceptable(0))
    }

    #[doc(alias = "UpdateChargeDoneCurrent")]
    fn update_charge_done_current(&mut self) -> Result {
        // The current needs this long to settle.
        const SETTLE_TIME: TimeSpan = TimeSpan::from_secs(2);

        let current = if now() - self.changed_at >= SETTLE_TIME {
            self.battery.current()?
        } else if self.is_charge_terminated()? {
            0
        } else {
            return Ok(());
        };
        self.arbiter.set_battery_done_current(current);
        Ok(())
    }

    /// Chooses the rule for the current state of the battery and tells it to the charger.
    #[doc(alias = "UpdateCharger")]
    fn update_charger(&mut self) -> Result {
        let temperature = self.battery.temperature()?;
        let is_below = |limit: i32| temperature < limit as f32;
        let level = if is_below(self.parameters.temp_min) {
            BatteryTemperatureLevel::TooLow
        } else if is_below(self.parameters.temp_low) {
            BatteryTemperatureLevel::Low
        } else if is_below(self.parameters.temp_high) {
            BatteryTemperatureLevel::Medium
        } else if is_below(self.parameters.temp_max) {
            BatteryTemperatureLevel::High
        } else {
            BatteryTemperatureLevel::TooHigh
        };
        self.arbiter.set_battery_temperature_level(level);

        let millivolts = self.battery.average_v_cell()?;
        self.arbiter.set_battery_average_v_cell(millivolts);
        let percentage = self.battery.voltage_fuel_gauge_percentage()?;
        self.arbiter
            .set_battery_voltage_fuel_gauge_percentage(percentage);
        self.update_charge_done_current()?;
        self.arbiter.set_power_state(PowerState::ShutdownChargeMain);
        self.apply_rule()
    }

    /// The charger pauses while its limits change. Lower limits come before higher ones, so that
    /// the battery never gets more than both rules allow.
    #[doc(alias = "ApplyArbiterRule")]
    fn apply_rule(&mut self) -> Result {
        let rule = self
            .arbiter
            .selected_rule()
            .expect("there is a rule for every state of the battery");
        let old_state = self.charge_current_state;
        if !rule.reinitialize_charger || old_state != ChargeCurrentState::NotCharging {
            self.set_charge_current_state(ChargeCurrentState::NotCharging)?;
        }

        let current_limit = rule.fast_charge_current_limit;
        let voltage_limit = rule
            .charge_voltage_limit
            .min(self.arbiter.charge_voltage_limit());

        if current_limit < self.fast_charge_current_limit {
            self.set_fast_charge_current_limit(current_limit)?;
        }
        if voltage_limit < self.charge_voltage_limit {
            self.set_charge_voltage_limit(voltage_limit)?;
        }
        if rule.battery_compensation < self.battery_compensation {
            self.set_battery_compensation(rule.battery_compensation)?;
        }
        if rule.voltage_clamp != self.voltage_clamp {
            self.set_voltage_clamp(rule.voltage_clamp)?;
        }
        if rule.battery_compensation > self.battery_compensation {
            self.set_battery_compensation(rule.battery_compensation)?;
        }
        if current_limit > self.fast_charge_current_limit {
            self.set_fast_charge_current_limit(current_limit)?;
        }
        if voltage_limit > self.charge_voltage_limit {
            self.set_charge_voltage_limit(voltage_limit)?;
        }

        // A charger that charged before stays paused until the next time, like upstream.
        if rule.reinitialize_charger && old_state != ChargeCurrentState::Charging {
            self.set_charge_current_state(ChargeCurrentState::Charging)?;
        }
        Ok(())
    }

    /// Upstream reads these values for a log that it does not write yet.
    #[doc(alias = "PrintBatteryStatus")]
    fn read_status(&self) -> Result {
        self.battery.average_current()?;
        self.battery.current()?;
        self.battery.temperature()?;
        self.battery.voltage_fuel_gauge_percentage()?;
        Ok(())
    }

    /// Leaves the screen on if it shows that the battery charges.
    #[doc(alias = "LoopCheckBattery")]
    fn wait_for_charge<B: Board>(
        &mut self,
        board: &B,
        screen: &mut Screen<'_, B>,
        boot_reason: BootReason,
    ) -> Result<Outcome> {
        const STATUS_INTERVAL: TimeSpan = TimeSpan::from_secs(10);
        const INTERVAL: TimeSpan = TimeSpan::from_millis(20);
        const SHUT_DOWN: Outcome = Err(PowerAction::ShutDown);

        let is_quasi_off = boot_reason == BootReason::RtcAlarm2;
        let is_started_by_charger = boot_reason == BootReason::AcOk;

        if is_started_by_charger {
            let Ok(charge) = self.battery.charge_percentage() else {
                return Ok(SHUT_DOWN);
            };
            screen.show_charging(display_percentage(charge.into()));
            thread::sleep(TimeSpan::from_secs(2));
        }

        let mut last_status = TimeSpan::ZERO;
        loop {
            let Ok(charge) = self.battery.charge_percentage() else {
                return Ok(SHUT_DOWN);
            };
            let Ok(voltage) = self.battery.average_v_cell() else {
                return Ok(SHUT_DOWN);
            };
            let Ok(is_ac_ok) = open_pmic(board).is_ac_ok() else {
                return Ok(SHUT_DOWN);
            };

            if is_quasi_off {
                if charge >= FULL_CHARGE || self.is_charge_done()? {
                    return Ok(SHUT_DOWN);
                }
            } else {
                let enough_voltage = if is_ac_ok {
                    ENOUGH_VOLTAGE_WITH_CHARGER
                } else {
                    ENOUGH_VOLTAGE
                };
                if charge >= ENOUGH_CHARGE || voltage >= enough_voltage {
                    let _ = self.read_status();
                    return Ok(Ok(()));
                }
            }

            let time = now();
            if time - last_status >= STATUS_INTERVAL {
                last_status = time;
                let _ = self.read_status();
            }

            if !is_ac_ok {
                let _ = self.read_status();
                if !is_quasi_off && !screen.is_on() {
                    screen.show_low_battery();
                }
                return Ok(SHUT_DOWN);
            }

            if is_quasi_off || is_started_by_charger {
                match open_pmic(board).is_power_button_pressed() {
                    Ok(false) => {}
                    Ok(true) => return Ok(Err(PowerAction::Reboot)),
                    Err(_) => return Ok(SHUT_DOWN),
                }
            }

            if !is_quasi_off && !screen.is_on() {
                screen.show_charging(1);
            }
            thread::sleep(INTERVAL);
            self.update_charger()?;
        }
    }
}
