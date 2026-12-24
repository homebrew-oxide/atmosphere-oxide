// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_cal::{BATTERY_VENDOR_SIZE, battery_vendor, battery_version};
use ams_display::FrameBuffer;
use ams_gpio::Pad;
use ams_gpio::device_code::BATT_CHG_ENABLE_N;
use ams_gpio::driver::set_initial_wake_config;
use ams_i2c::Device;
use ams_i2c::device_code::{BQ24193, MAX17050};
use ams_os::{expect_success, thread};
use ams_powctl::{Battery, ChargeParameters, Charger};
use ams_results::Result;
use ams_smc::HardwareType;
use ams_spl::BootReason;
use ams_util::TimeSpan;

use crate::{
    Board, PowerAction, Screen, check_battery, detect_boot_reason, is_usb_clock_valid, power_off,
    set_initial_clock_outputs,
};

struct PowerSupply<C, P, B> {
    charger: Charger<C, P>,
    battery: Battery<B>,
    parameters: &'static ChargeParameters,
}

/// Sets up the charger first and then the battery. It works without calibration data.
fn open_power_supply(
    board: &impl Board,
) -> Result<PowerSupply<impl Device, impl Pad, impl Device>> {
    const DEFAULT_VENDOR: [u8; BATTERY_VENDOR_SIZE] = {
        let mut vendor = [0; BATTERY_VENDOR_SIZE];
        vendor[7] = b'A';
        vendor
    };

    let charger = Charger::new(board.open_device(BQ24193)?, || {
        board.open_pad(BATT_CHG_ENABLE_N)
    })?;
    let (vendor, version) = match board.open_calibration() {
        Ok(partition) => (battery_vendor(&partition), battery_version(&partition)),
        Err(error) => (Err(error), Err(error)),
    };
    let vendor = vendor.unwrap_or(DEFAULT_VENDOR);
    let version = version.unwrap_or(0);
    Ok(PowerSupply {
        charger,
        battery: Battery::new(board.open_device(MAX17050)?, &vendor, version)?,
        parameters: ChargeParameters::for_battery(version, board.hardware_type()),
    })
}

/// Prepares the console for the rest of the system, which can take as long as the battery needs to
/// charge. It does not return if the console has to turn off or restart instead.
///
/// The model Calcio has neither a battery nor a display.
///
/// # Panics
///
/// Panics if a chip does not answer.
#[doc(alias(
    "CheckClock",
    "SetInitialPinmuxConfiguration",
    "CheckAndRepairBootImages"
))]
pub fn prepare_console(board: &impl Board, frame_buffer: FrameBuffer) {
    let hardware_type = board.hardware_type();
    let has_battery = hardware_type != HardwareType::CALCIO;
    let supply = has_battery.then(|| expect_success(open_power_supply(board)));

    if !is_usb_clock_valid(board.clk_rst()) {
        thread::sleep(TimeSpan::from_secs(1));
        let battery = supply.as_ref().map(|supply| &supply.battery);
        power_off(board, PowerAction::Reboot, battery);
    }

    let boot_reason = detect_boot_reason(board);
    if let Some(PowerSupply {
        charger,
        battery,
        parameters,
    }) = &supply
    {
        let mut screen = Screen::new(board, frame_buffer);
        if !matches!(boot_reason, BootReason::AcOk | BootReason::RtcAlarm2) {
            screen.show_splash();
        }
        let screen = &mut screen;
        let result = check_battery(board, screen, charger, battery, parameters, boot_reason);
        if let Err(action) = result {
            power_off(board, action, Some(battery));
        }
    }

    let pads = ams_pinmux::Driver::new(board.pinmux());
    pads.set_initial_config(hardware_type, board.log_port());
    pads.set_initial_drive_pad_config(hardware_type);
    set_initial_wake_config(board.wake_controller(), hardware_type);
    if has_battery {
        set_initial_clock_outputs(board.pmc());
    }

    if board.repair_boot_images() {
        let battery = supply.as_ref().map(|supply| &supply.battery);
        power_off(board, PowerAction::Reboot, battery);
    }
}
