// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_dd::DataCache;
use ams_exo_soc::gpio::{Gpio, Port};
use ams_reg::Registers;
use ams_tegra::apb_misc::ApbMisc;
use ams_tegra::clkrst::ClkRst;
use ams_tegra::mipi_cal::MipiCal;
use ams_tegra::pinmux::Pinmux;
use ams_tegra::pmc::Pmc;
use ams_util::Timer;

use crate::registers::dc::Dc;
use crate::registers::dsi::Dsi;

/// The devices that the display depends on.
///
/// Other drivers own most of them, so a program puts the parts together here.
pub trait DisplayHardware: Timer + DataCache {
    fn clk_rst(&self) -> &impl Registers<ClkRst>;
    fn pmc(&self) -> &impl Registers<Pmc>;
    fn apb_misc(&self) -> &impl Registers<ApbMisc>;
    fn pinmux(&self) -> &impl Registers<Pinmux>;
    fn gpio(&self) -> &impl Registers<Gpio>;
    fn mipi_cal(&self) -> &impl Registers<MipiCal>;
    fn dc(&self) -> &impl Registers<Dc>;
    fn dsi(&self) -> &impl Registers<Dsi>;

    /// Writes a register of the MAX77620 power chip. Errors are ignored.
    fn write_pmic(&self, register: u8, value: u8);

    /// Writes several registers of the MAX77620, in this order. A program that has to open the chip
    /// first can do that once for all of them.
    fn write_pmic_registers(&self, writes: &[(u8, u8)]) {
        for (register, value) in writes {
            self.write_pmic(*register, *value);
        }
    }

    /// Prepares the driver for pulse width modulation, if there is one, before
    /// the first [`Self::set_backlight`]. Only [`Stage::System`](crate::Stage::System) calls this,
    /// and it has connected the pin to the controller then.
    fn prepare_backlight(&self) {}

    /// Changes the backlight of panels that have a pin for it, in percent.
    ///
    /// Without a driver for pulse width modulation, it is just on or off.
    #[doc(alias = "EnableBacklightForGeneric")]
    fn set_backlight(&self, brightness: u32) {
        let register = Port::V.output();
        if brightness == 0 {
            self.gpio().clear_bits(register, 1);
        } else {
            self.gpio().set_bits(register, 1);
        }
    }
}
