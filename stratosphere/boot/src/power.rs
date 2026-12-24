// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_common::TargetFirmware;
use ams_i2c::Device;
use ams_os::{expect_success, target_firmware, thread};
use ams_powctl::Battery;
use ams_smc::HardwareType;
use ams_util::TimeSpan;

use crate::pmic::open_pmic;
use crate::{Board, Pmic};

/// What the program does instead of starting the rest of the system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerAction {
    ShutDown,
    Reboot,
}

/// Turns the console off or restarts it. The older generation of the processor restarts with the
/// payload.
///
/// # Panics
///
/// Panics if the power chip does not answer, or if the console is still on after five seconds.
#[doc(alias("ShutdownSystem", "RebootSystem"))]
pub fn power_off(
    board: &impl Board,
    action: PowerAction,
    battery: Option<&Battery<impl Device>>,
) -> ! {
    let hardware_type = board.hardware_type();
    let has_payload = matches!(hardware_type, HardwareType::ICOSA | HardwareType::COPPER);
    if action == PowerAction::Reboot && has_payload {
        board.reboot_to_payload();
    }

    // The bus stays on until the console is off.
    let pmic = open_pmic(board);
    let result = pmic.power_off(action, |pmic| {
        if target_firmware() < TargetFirmware::V23_0_0
            && let Some(battery) = battery
        {
            prepare_battery(pmic, battery, hardware_type);
        }
    });
    expect_success(result);
    thread::sleep(TimeSpan::from_secs(5));
    panic!("the console is still on");
}

/// Lets the fuel gauge turn off together with the console, unless the console is charging.
#[doc(alias = "FinalizeBattery")]
fn prepare_battery(
    pmic: &Pmic<impl Device>,
    battery: &Battery<impl Device>,
    hardware_type: HardwareType,
) {
    let Ok(is_enabled) = battery.is_i2c_shutdown_enabled() else {
        return;
    };
    let is_charged = hardware_type == HardwareType::HOAG
        && battery
            .charge_percentage()
            .map_or(true, |charge| charge >= 80.0);
    let is_ac_ok = pmic.is_ac_ok().unwrap_or(true);
    let should_enable = !is_ac_ok && !is_charged;
    if is_enabled != should_enable {
        // The console turns off either way.
        let _ = battery.set_i2c_shutdown_enabled(should_enable);
    }
}
