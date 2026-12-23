// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_exo_soc::fuse::HardwareType;
use ams_reg::Registers;
use ams_tegra::gpio::Gpio;
use ams_tegra::pmc::Pmc;
use ams_wec::WakeController;

use super::initial_config_tables::*;
use super::{PADS, pins};
use crate::Direction;

fn tables(hardware_type: HardwareType) -> (&'static [PadConfig], &'static [WakeConfig]) {
    match hardware_type {
        HardwareType::Icosa => (ICOSA_PADS, ICOSA_WAKE_EVENTS),
        HardwareType::Hoag => (HOAG_PADS, HOAG_WAKE_EVENTS),
        HardwareType::Iowa => (IOWA_PADS, IOWA_WAKE_EVENTS),
        HardwareType::Calcio => (CALCIO_PADS, CALCIO_WAKE_EVENTS),
        HardwareType::Aula => (AULA_PADS, AULA_WAKE_EVENTS),
        HardwareType::Copper | HardwareType::Undefined => {
            panic!("no pads for {hardware_type:?}")
        }
    }
}

/// Gives all pads the state that the console starts with.
///
/// # Panics
///
/// Panics if there is no configuration for the model.
#[doc(alias = "SetInitialGpioConfig")]
pub fn set_initial_pad_config(registers: &impl Registers<Gpio>, hardware_type: HardwareType) {
    for (code, direction, value) in tables(hardware_type).0 {
        let pin = PADS
            .iter()
            .find(|pad| pad.device_code == *code)
            .and_then(|pad| pad.pin)
            .expect("all configured pads have a pin");
        pins::configure(registers, pin);
        pins::set_direction(registers, pin, *direction);
        if *direction == Direction::Output {
            pins::set_value(registers, pin, *value);
        }
    }
}

/// Gives all wake events the state that the console starts with.
///
/// # Panics
///
/// Panics if there is no configuration for the model.
#[doc(alias = "SetInitialWakePinConfig")]
pub fn set_initial_wake_config(
    controller: &WakeController<impl Registers<Pmc>>,
    hardware_type: HardwareType,
) {
    for (event, is_enabled, level) in tables(hardware_type).1 {
        controller.set_level(*event, *level);
        controller.set_enabled(*event, *is_enabled);
    }
}
