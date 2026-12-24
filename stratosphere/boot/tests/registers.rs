// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Clocks and pads that the program controls through registers.

use ams_boot::{Clocks, is_usb_clock_valid, lower_pad_voltage, set_initial_clock_outputs};
use ams_common::TargetFirmware;
use ams_exo_mock::{Block, Bus};
use ams_i2c::device_code::I2C5;
use ams_os::set_target_firmware;
use ams_pcv::{Clock, ClockControl, Module, ModuleControl};
use ams_reg::Register;
use ams_svc_user::simulation;
use ams_tegra::clkrst::ClkRst;
use ams_tegra::pmc::{CLK_OUT_CNTRL, PWR_DET, PWR_DET_VAL, Pmc};
use ams_util::TimeSpan;

#[test]
fn clocks_for_the_backlight_and_a_bus() {
    simulation::run(|| {
        let bus = Bus::new();
        let clocks = Clocks(bus.block::<ClkRst>("clk_rst"));
        clocks.set_reset(Module::Pwm, true).unwrap();
        clocks.set_clock_rate(Module::Pwm, 45_333_333).unwrap();
        clocks.set_reset(Module::Pwm, false).unwrap();
        clocks.set_clock_enabled(Module::Pwm, false).unwrap();
        let expected = [
            ("clk_rst", 0x004, 0x2_0000),
            ("clk_rst", 0x010, 0x2_0000),
            ("clk_rst", 0x110, 0x10),
            ("clk_rst", 0x110, 0x10),
            ("clk_rst", 0x004, 0),
            ("clk_rst", 0x010, 0),
        ];
        assert_eq!(bus.take_writes(), expected);
        assert_eq!(simulation::now(), TimeSpan::from_micros(4));

        let clock = clocks.open_clock(I2C5).unwrap();
        clock.set_reset(true);
        clock.set_rate(1);
        clock.set_reset(false);
        let expected = [
            ("clk_rst", 0x008, 0x8000),
            ("clk_rst", 0x014, 0x8000),
            ("clk_rst", 0x128, 0x04),
            ("clk_rst", 0x128, 0x04),
            ("clk_rst", 0x008, 0),
        ];
        assert_eq!(bus.take_writes(), expected);
    });
}

#[test]
fn pads_and_clock_outputs() {
    simulation::run(|| {
        let pmc: Block<Pmc> = Bus::new().block("pmc");
        pmc.preset(PWR_DET_VAL, 0xFFFF_FFFF);
        lower_pad_voltage(&pmc);
        assert_eq!(pmc.peek(PWR_DET), 0x00A4_2000);
        assert_eq!(pmc.peek(PWR_DET_VAL), 0xFF5B_DFFF);
        assert_eq!(simulation::now(), TimeSpan::from_micros(100));

        for (version, expected) in [
            (TargetFirmware::V5_1_0, 0x00C4),
            (TargetFirmware::V6_0_0, 0xC4C4),
        ] {
            set_target_firmware(version);
            pmc.preset(CLK_OUT_CNTRL, 0);
            set_initial_clock_outputs(&pmc);
            assert_eq!(pmc.peek(CLK_OUT_CNTRL), expected);
        }
    });
}

#[test]
fn clock_for_usb_needs_the_right_divisors() {
    const PLLU_BASE: Register<ClkRst> = Register::new(0x0C0);
    const UTMIP_PLL_CFG0: Register<ClkRst> = Register::new(0x480);

    let clk_rst: Block<ClkRst> = Bus::new().block("clk_rst");
    clk_rst.preset(PLLU_BASE, 0xFFE1_1902);
    clk_rst.preset(UTMIP_PLL_CFG0, 0xFF19_01FF);
    assert!(is_usb_clock_valid(&clk_rst));
    clk_rst.preset(PLLU_BASE, 0xFFE1_1903);
    assert!(!is_usb_clock_valid(&clk_rst));
    clk_rst.preset(PLLU_BASE, 0xFFE1_1902);
    clk_rst.preset(UTMIP_PLL_CFG0, 0xFF19_02FF);
    assert!(!is_usb_clock_valid(&clk_rst));
}
