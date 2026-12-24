// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Stops the console if somebody started it in the middle of a repair.

use ams_dd::DeviceCode;
use ams_gpio::{Direction, Pad, device_code};
use ams_os::{expect_success, system_tick, target_firmware, thread, tick_to_time_span};
use ams_results::{Result, fatal};
use ams_settings::SystemSettings;
use ams_sf::TargetFirmware;
use ams_svc::Tick;
use ams_util::TimeSpan;
use nx_services::ServiceManager;
use nx_services::fs::{FileSystemProxy, GameCardAttribute};
use nx_sf::Transport;

use crate::power::is_pressed;
use crate::{Service, System};

/// Returns whether the button to increase the volume is held for a second.
fn is_volume_button_held<P: Pad>(open_pad: impl FnOnce(DeviceCode) -> Result<P>) -> bool {
    let Ok(button) = open_pad(device_code::BUTTON_VOL_UP) else {
        return false;
    };
    expect_success(button.set_direction(Direction::Input));

    let start = system_tick();
    loop {
        if !is_pressed(&button) {
            return false;
        }
        thread::sleep(TimeSpan::from_millis(100));
        if tick_to_time_span(Tick(system_tick().0 - start.0)) >= TimeSpan::from_secs(1) {
            return true;
        }
    }
}

/// Returns whether there is a game card that repairs the console.
#[doc(alias = "IsTimeReviserCartridgeInserted")]
pub fn is_repair_tool_inserted<T: Transport>(services: &ServiceManager<T>) -> nx_sf::Result<bool> {
    let device = FileSystemProxy::open_with_sessions(services, 1)?.open_device_operator()?;
    if !device.is_game_card_inserted()? {
        return Ok(false);
    }
    let attribute = device.game_card_attribute(device.game_card_handle()?)?;
    let attribute = GameCardAttribute::from_bits_retain(attribute.into());
    Ok(attribute.contains(GameCardAttribute::REPAIR_TOOL_FLAG))
}

/// Reports an error if a repair is not finished.
#[doc(alias = "CheckRepairStatus")]
pub fn check_repair_status<S: System, P: Pad>(
    service: &Service<S>,
    settings: &SystemSettings,
    open_pad: impl FnOnce(DeviceCode) -> Result<P>,
    is_repair_tool_inserted: impl FnOnce() -> bool,
) {
    let firmware = target_firmware();
    if firmware >= TargetFirmware::V3_0_0
        && settings.is_in_repair() == Ok(true)
        && !is_volume_button_held(open_pad)
    {
        let _ = service.throw_own(Err(fatal::IN_REPAIR_WITHOUT_VOL_HELD));
    }

    // Upstream does this if the card is there, although the error says that it is not.
    if firmware >= TargetFirmware::V5_0_0
        && settings.requires_repair_time_reviser() == Ok(true)
        && is_repair_tool_inserted()
    {
        let _ = service.throw_own(Err(fatal::IN_REPAIR_WITHOUT_TIME_REVISER_CARTRIDGE));
    }
}
