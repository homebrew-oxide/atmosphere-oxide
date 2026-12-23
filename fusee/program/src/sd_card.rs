// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The pads of the SD card.

use ams_reg::Registers;
use ams_tegra::Switch;
use ams_tegra::pinmux::{self as regs, AuxPupd, AuxTristate, Pinmux, Sdmmc1Function};

/// Connects the SD card to its controller.
///
/// The `boot` module does it for the system, but that is not running yet.
#[doc(alias = "ConfigureInitialSdCardPinmux")]
pub fn setup_pads(pinmux: &impl Registers<Pinmux>) {
    let passthrough = regs::AUX_TRISTATE.value(AuxTristate::Passthrough);
    let pads = [
        (regs::AUX_SDMMC1_CLK, AuxPupd::PullDown),
        (regs::AUX_SDMMC1_CMD, AuxPupd::PullUp),
        (regs::AUX_SDMMC1_DAT3, AuxPupd::PullUp),
        (regs::AUX_SDMMC1_DAT2, AuxPupd::PullUp),
        (regs::AUX_SDMMC1_DAT1, AuxPupd::PullUp),
        (regs::AUX_SDMMC1_DAT0, AuxPupd::PullUp),
    ];
    for (register, pull) in pads {
        // The function has the same place and number for all six.
        pinmux.modify(
            register,
            regs::AUX_E_INPUT.value(Switch::Enable)
                | passthrough
                | regs::AUX_PUPD.value(pull)
                | regs::AUX_SDMMC1_CLK_PM.value(Sdmmc1Function::Sdmmc1),
        );
    }

    pinmux.modify(
        regs::AUX_DMIC3_CLK,
        regs::AUX_E_OD.value(Switch::Disable)
            | regs::AUX_E_INPUT.value(Switch::Disable)
            | passthrough
            | regs::AUX_DMIC3_CLK_PM.value(regs::AuxDmic3ClkPm::Rsvd2),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Model, TestPlatform};

    #[test]
    fn sets_the_pads_like_upstream() {
        let platform = TestPlatform::new(Model::Icosa);
        let devices = platform.devices();
        setup_pads(devices.pins.pinmux());
        platform.check(7, 0xED52_2C10_92CC_2C3C);
    }
}
