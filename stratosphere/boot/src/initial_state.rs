// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_common::TargetFirmware;
use ams_os::{target_firmware, thread};
use ams_reg::{FieldSet, Register, Registers};
use ams_tegra::clkrst::ClkRst;
use ams_tegra::pmc::{CLK_OUT_CNTRL, PWR_DET, PWR_DET_VAL, Pmc};
use ams_util::TimeSpan;

/// Lowers the voltage of some groups of pads from 3.3 to 1.8 volts.
#[doc(alias = "ChangeGpioVoltageTo1_8v")]
pub fn lower_pad_voltage(pmc: &impl Registers<Pmc>) {
    const SDMMC3: u32 = 1 << 13;
    const AUDIO_HV: u32 = 1 << 18;
    const GPIO: u32 = 1 << 21;
    const SPI_HV: u32 = 1 << 23;
    const PADS: u32 = SDMMC3 | AUDIO_HV | GPIO | SPI_HV;

    pmc.modify(PWR_DET, FieldSet::new(PADS, PADS));
    pmc.modify(PWR_DET_VAL, FieldSet::new(PADS, 0));
    thread::sleep(TimeSpan::from_micros(100));
}

/// Turns on the clocks that the processor supplies to other chips.
#[doc(alias = "SetInitialClockConfiguration")]
pub fn set_initial_clock_outputs(pmc: &impl Registers<Pmc>) {
    let mask = match target_firmware() >= TargetFirmware::V6_0_0 {
        true => 0xC4C4,
        false => 0x00C4,
    };
    pmc.modify(CLK_OUT_CNTRL, FieldSet::new(mask, mask));
}

/// Returns whether the clock of USB has the divisors that it needs.
#[doc(alias = "IsUsbClockValid")]
pub fn is_usb_clock_valid(clk_rst: &impl Registers<ClkRst>) -> bool {
    const PLLU_BASE: Register<ClkRst> = Register::new(0x0C0);
    const UTMIP_PLL_CFG0: Register<ClkRst> = Register::new(0x480);
    const PLLU_DIVISORS: FieldSet<ClkRst> = FieldSet::new(0x1F_FFFF, 1 << 16 | 25 << 8 | 2);
    const UTMIP_DIVISORS: FieldSet<ClkRst> = FieldSet::new(0xFF_FF00, 25 << 16 | 1 << 8);

    let (pllu, utmip) = (clk_rst.read(PLLU_BASE), clk_rst.read(UTMIP_PLL_CFG0));
    PLLU_DIVISORS.matches(pllu) && UTMIP_DIVISORS.matches(utmip)
}
