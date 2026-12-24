// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_i2c::Device;
use ams_i2c::device_code::MAX77620_PMIC;
use ams_os::expect_success;
use ams_powctl::retry;
use ams_results::Result;

use crate::{Board, PowerAction};

/// The addresses of the registers.
mod register {
    pub const ON_OFF_IRQ: u8 = 0x0B;
    pub const NV_ERC: u8 = 0x0C;
    pub const ON_OFF_STAT: u8 = 0x15;
    pub const ON_OFF_CNFG1: u8 = 0x41;
    pub const ON_OFF_CNFG2: u8 = 0x42;
}

/// The MAX77620, which supplies the console and turns it off.
///
/// Everything that fails is tried again for up to ten seconds.
#[derive(Debug)]
#[doc(alias = "PmicDriver")]
pub struct Pmic<D>(D);

impl<D: Device> Pmic<D> {
    pub const fn new(device: D) -> Self {
        Self(device)
    }

    fn read(&self, address: u8) -> Result<u8> {
        retry(|| self.0.read_register(address))
    }

    pub(crate) fn write(&self, address: u8, value: u8) -> Result {
        retry(|| self.0.write_register(address, value))
    }

    /// Returns whether the console is connected to a charger.
    #[doc(alias = "GetAcOk")]
    pub fn is_ac_ok(&self) -> Result<bool> {
        Ok(self.read(register::ON_OFF_STAT)? & 0x02 != 0)
    }

    /// Returns what has happened to the inputs that turn the console on. The chip forgets it then.
    #[doc(alias = "GetOnOffIrq")]
    pub fn on_off_irq(&self) -> Result<u8> {
        self.read(register::ON_OFF_IRQ)
    }

    /// Returns why the chip turned off the last time.
    #[doc(alias = "GetNvErc")]
    pub fn nv_erc(&self) -> Result<u8> {
        self.read(register::NV_ERC)
    }

    /// Returns whether somebody has pressed the power button.
    #[doc(alias = "GetPowerButtonPressed")]
    pub fn is_power_button_pressed(&self) -> Result<bool> {
        Ok(self.on_off_irq()? & 0x08 != 0)
    }

    /// Turns the console off or restarts it, which takes a moment. `prepare` runs right before that.
    #[doc(alias("ShutdownSystem", "RebootSystem"))]
    pub fn power_off(&self, action: PowerAction, prepare: impl FnOnce(&Self)) -> Result {
        const WAKE_AFTER_RESET: u8 = 0x80;
        const SOFT_RESET: u8 = 0x80;

        let value = self.read(register::ON_OFF_CNFG2)? & !WAKE_AFTER_RESET;
        let wake = match action {
            PowerAction::Reboot => WAKE_AFTER_RESET,
            PowerAction::ShutDown => 0,
        };
        self.write(register::ON_OFF_CNFG2, value | wake)?;
        let value = self.read(register::ON_OFF_CNFG1)?;
        prepare(self);
        self.write(register::ON_OFF_CNFG1, value | SOFT_RESET)
    }
}

/// Opens the chip for one use. The bus is off in between, like upstream.
pub(crate) fn open_pmic(board: &impl Board) -> Pmic<impl Device> {
    Pmic::new(expect_success(board.open_device(MAX77620_PMIC)))
}
