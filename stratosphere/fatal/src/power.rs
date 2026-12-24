// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The battery, the buttons and the end of a crash.

use ams_dd::DeviceCode;
use ams_gpio::{Direction, Pad, Value, device_code};
use ams_os::{expect_success, system_tick, target_firmware, thread, tick_to_time_span};
use ams_results::Result;
use ams_sf::TargetFirmware;
use ams_svc::Tick;
use ams_util::TimeSpan;
use nx_services::bpc::{BoardPowerControl, SleepButtonState};
use nx_services::psm::{BatteryVoltageState, PowerStateManager};
use nx_services::spsm;
use nx_sf::Transport;

use crate::Incident;

/// How long the other tasks wait for the report.
const REPORT_TIMEOUT: TimeSpan = TimeSpan::from_secs(1);

fn time_since(start: Tick) -> TimeSpan {
    tick_to_time_span(Tick(system_tick().0 - start.0))
}

/// Turns the console off if the battery does not recover soon. Returns whether it did so.
#[doc(alias = "TryShutdown")]
fn shut_down_unless_charged<T: Transport>(
    battery: &PowerStateManager<T>,
    board: &BoardPowerControl<T>,
) -> bool {
    #[doc(alias = "MaxShutdownWaitInterval")]
    const TIMEOUT: TimeSpan = TimeSpan::from_secs(30);

    let start = system_tick();
    while time_since(start) <= TIMEOUT {
        match battery.battery_voltage_state() {
            Err(_) | Ok(BatteryVoltageState::NEEDS_SHUTDOWN) => break,
            Ok(BatteryVoltageState::NORMAL) => return false,
            Ok(_) => thread::sleep(TimeSpan::from_secs(1)),
        }
    }
    let _ = board.shutdown_system();
    true
}

/// Turns the console off when the battery is empty.
#[doc(alias = "PowerControlTask")]
#[doc(alias = "MonitorBatteryState")]
pub fn watch_battery<T: Transport>(
    incident: &Incident,
    battery: &PowerStateManager<T>,
    board: &BoardPowerControl<T>,
) {
    let state = || match battery.battery_voltage_state() {
        Ok(state) => state,
        Err(_) => BatteryVoltageState::NEEDS_SHUTDOWN,
    };

    if state() == BatteryVoltageState::NEEDS_SHUTDOWN {
        incident.report_done.wait_timeout(REPORT_TIMEOUT);
        shut_down_unless_charged(battery, board);
        return;
    }
    incident.battery_checked.signal();

    loop {
        let is_low = matches!(
            state(),
            BatteryVoltageState::NEEDS_SHUTDOWN | BatteryVoltageState::NEEDS_SLEEP
        );
        if is_low && shut_down_unless_charged(battery, board) {
            return;
        }
        thread::sleep(TimeSpan::from_secs(5));
    }
}

fn is_power_button_held<T: Transport>(board: &BoardPowerControl<T>) -> bool {
    if target_firmware() >= TargetFirmware::V14_0_0 {
        board.power_button() == Ok(true)
    } else if target_firmware() >= TargetFirmware::V2_0_0 {
        board.sleep_button_state() == Ok(SleepButtonState::HELD)
    } else {
        false
    }
}

/// Restarts the console when the user pushes a button, or after the time from the settings.
#[doc(alias = "PowerButtonObserveTask")]
#[doc(alias = "WaitForPowerButton")]
pub fn restart_on_button<P: Pad, T: Transport>(
    incident: &Incident,
    open_pad: impl Fn(DeviceCode) -> Result<P>,
    board: &BoardPowerControl<T>,
) {
    incident.report_done.wait_timeout(REPORT_TIMEOUT);

    let config = &incident.config;
    let start = system_tick();
    let is_over = |interval: Option<TimeSpan>| interval.is_some_and(|it| time_since(start) >= it);
    let quest_interval = config.is_quest.then_some(config.quest_reboot_interval);

    let buttons = [device_code::BUTTON_VOL_UP, device_code::BUTTON_VOL_DN]
        .map(|button| open_pad(button).ok());
    for button in buttons.iter().flatten() {
        expect_success(button.set_direction(Direction::Input));
    }

    while !is_over(config.auto_reboot_interval)
        && !is_over(quest_interval)
        && !buttons.iter().flatten().any(is_pressed)
        && !is_power_button_held(board)
    {
        thread::sleep(TimeSpan::from_millis(100));
    }
    let _ = board.reboot_system();
}

/// Returns whether a button is pressed, which connects its pad to the ground.
pub(crate) fn is_pressed(button: &impl Pad) -> bool {
    expect_success(button.value()) == Value::Low
}

/// Keeps the console from sleeping and from starting anything.
#[doc(alias = "StateTransitionStopTask")]
pub fn stop_state_transitions<T: Transport>(power: &spsm::PowerStateManager<T>) {
    let _ = power.put_error_state();
}
