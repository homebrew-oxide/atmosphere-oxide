// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The SD card.

use ams_fat::BlockDevice;
use ams_reg::Registers;
use ams_sdmmc::{HostController, SdCard};
use ams_tegra::Switch;
use ams_tegra::pinmux::{self as regs, AuxPupd, AuxTristate, Pinmux, Sdmmc1Function};

use crate::Error;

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

/// The SD card as the device of a file system.
#[derive(Debug)]
pub struct CardDevice<'a, H>(SdCard<'a, H>);

impl<'a, H: HostController> CardDevice<'a, H> {
    /// Turns the card on. `work_buffer` is for the driver, see [`SdCard::new`].
    #[doc(alias = "InitializeSdCard")]
    pub fn start(host: H, work_buffer: &'a mut [u8]) -> Result<Self, Error> {
        let mut card = SdCard::new(host, work_buffer, None);
        card.initialize();
        card.activate()
            .map_err(|error| Error::Device("initialize the SD card", error))?;
        Ok(Self(card))
    }

    /// The size of the card.
    pub fn sector_count(&self) -> Result<u32, Error> {
        self.0
            .memory_capacity()
            .map_err(|error| Error::Device("get the size of the SD card", error))
    }

    /// Turns the card off.
    #[doc(alias = "FinalizeSdCard")]
    pub fn stop(mut self) {
        self.0.deactivate();
        self.0.finalize();
    }
}

impl<H: HostController> BlockDevice for CardDevice<'_, H> {
    type Error = ams_results::Error;

    const BUFFER_ALIGNMENT: usize = ams_sdmmc::BUFFER_ALIGNMENT;

    fn read(&mut self, sector: u32, buffer: &mut [u8]) -> ams_results::Result {
        self.0.read(sector, buffer)
    }

    fn write(&mut self, sector: u32, buffer: &[u8]) -> ams_results::Result {
        self.0.write(sector, buffer)
    }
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
