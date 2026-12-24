// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_dd::DeviceCode;
use ams_os::thread;
use ams_pcv::{Clock, ClockControl, ClockHz, Module, ModuleControl, Regulator, VoltageControl};
use ams_reg::{FieldSet, Register, Registers};
use ams_results::Result;
use ams_tegra::Switch;
use ams_tegra::clkrst::{
    self, Bank, CLK_SOURCE_CLK_DIVISOR, CLK_SOURCE_CLK_SOURCE, ClkRst, Device,
};
use ams_util::TimeSpan;

/// PLLP, which has 408 MHz.
const SOURCE: u32 = 0;

/// How long a change of a clock needs.
const SETTLE_TIME: TimeSpan = TimeSpan::from_micros(2);

#[derive(Debug)]
#[doc(alias = "ClkRstDefinition")]
struct ClockInfo {
    device_code: DeviceCode,
    module: Module,
    device: Device,
    source: Register<ClkRst>,
    divisor: u32,
}

#[doc(alias = "ClkRstDefinitionMap")]
static CLOCKS: [ClockInfo; 7] = {
    use ams_i2c::device_code::{I2C1, I2C2, I2C3, I2C4, I2C5, I2C6};
    use ams_pwm::device_code::LCD_BACKLIGHT;

    const fn info(
        device_code: DeviceCode,
        module: Module,
        (bank, index): (Bank, u32),
        source: Register<ClkRst>,
        divisor: u32,
    ) -> ClockInfo {
        ClockInfo {
            device_code,
            module,
            device: Device::new(bank, index),
            source,
            divisor,
        }
    }

    // Devices have the same index in the registers for clocks and for resets.
    let i2c1 = (Bank::L, clkrst::CLK_ENB_I2C1_INDEX);
    let i2c2 = (Bank::H, clkrst::CLK_ENB_I2C2_INDEX);
    let i2c3 = (Bank::U, clkrst::CLK_ENB_I2C3_INDEX);
    let i2c4 = (Bank::V, clkrst::CLK_ENB_I2C4_INDEX);
    let i2c5 = (Bank::H, clkrst::CLK_ENB_I2C5_INDEX);
    let i2c6 = (Bank::X, clkrst::CLK_ENB_I2C6_INDEX);
    let pwm = (Bank::L, clkrst::CLK_ENB_PWM_INDEX);
    [
        info(I2C1, Module::I2c1, i2c1, clkrst::CLK_SOURCE_I2C1, 0x04),
        info(I2C2, Module::I2c2, i2c2, clkrst::CLK_SOURCE_I2C2, 0x04),
        info(I2C3, Module::I2c3, i2c3, clkrst::CLK_SOURCE_I2C3, 0x04),
        info(I2C4, Module::I2c4, i2c4, clkrst::CLK_SOURCE_I2C4, 0x04),
        info(I2C5, Module::I2c5, i2c5, clkrst::CLK_SOURCE_I2C5, 0x04),
        info(I2C6, Module::I2c6, i2c6, clkrst::CLK_SOURCE_I2C6, 0x04),
        info(
            LCD_BACKLIGHT,
            Module::Pwm,
            pwm,
            clkrst::CLK_SOURCE_PWM,
            0x10,
        ),
    ]
};

fn bit(device: Device, is_set: bool) -> FieldSet<ClkRst> {
    device.value(match is_set {
        true => Switch::Enable,
        false => Switch::Disable,
    })
}

impl ClockInfo {
    fn set_reset(&self, registers: &impl Registers<ClkRst>, is_asserted: bool) {
        let register = self.device.bank().reset();
        registers.modify(register, bit(self.device, is_asserted));
    }

    fn set_enabled(&self, registers: &impl Registers<ClkRst>, is_enabled: bool) {
        let register = self.device.bank().clock();
        registers.modify(register, bit(self.device, is_enabled));
    }

    fn set_rate(&self, registers: &impl Registers<ClkRst>) {
        self.set_enabled(registers, true);
        registers.modify(self.source, CLK_SOURCE_CLK_DIVISOR.value(self.divisor));
        thread::sleep(SETTLE_TIME);
        registers.modify(self.source, CLK_SOURCE_CLK_SOURCE.value(SOURCE));
        thread::sleep(SETTLE_TIME);
    }
}

/// Controls the clocks and resets of the I2C and PWM controllers through registers.
///
/// Each clock has one rate, whichever a driver asks for. The voltages are always on, and nothing
/// changes them.
///
/// # Panics
///
/// All functions panic for other devices.
#[derive(Clone, Copy, Debug)]
pub struct Clocks<R>(pub R);

impl<R> Clocks<R> {
    fn module(module: Module) -> &'static ClockInfo {
        let clock = CLOCKS.iter().find(|clock| clock.module == module);
        clock.unwrap_or_else(|| panic!("no clock for {module:?}"))
    }
}

impl<R: Registers<ClkRst>> ModuleControl for Clocks<R> {
    fn set_clock_enabled(&self, module: Module, is_enabled: bool) -> Result {
        Self::module(module).set_enabled(&self.0, is_enabled);
        Ok(())
    }

    fn set_clock_rate(&self, module: Module, _rate: ClockHz) -> Result {
        Self::module(module).set_rate(&self.0);
        Ok(())
    }

    fn set_reset(&self, module: Module, is_asserted: bool) -> Result {
        Self::module(module).set_reset(&self.0, is_asserted);
        Ok(())
    }
}

impl<R: Registers<ClkRst> + Clone> ClockControl for Clocks<R> {
    type Clock = DeviceClock<R>;

    fn open_clock(&self, device: DeviceCode) -> Result<DeviceClock<R>> {
        let clock = CLOCKS.iter().find(|clock| clock.device_code == device);
        Ok(DeviceClock {
            registers: self.0.clone(),
            info: clock.unwrap_or_else(|| panic!("no clock for {device:?}")),
        })
    }
}

/// The clock and the reset of one controller.
#[derive(Debug)]
pub struct DeviceClock<R> {
    registers: R,
    info: &'static ClockInfo,
}

impl<R: Registers<ClkRst>> Clock for DeviceClock<R> {
    fn set_reset(&self, is_asserted: bool) {
        self.info.set_reset(&self.registers, is_asserted);
    }

    fn set_rate(&self, _rate: ClockHz) {
        self.info.set_rate(&self.registers);
    }

    /// # Panics
    ///
    /// Always panics, like upstream. The drivers only need this before the console sleeps.
    fn disable(&self) {
        panic!("the clocks always run");
    }
}

impl<R> VoltageControl for Clocks<R> {
    type Regulator = AlwaysOn;

    fn open_regulator(&self, _device: DeviceCode) -> Result<AlwaysOn> {
        Ok(AlwaysOn)
    }
}

/// A voltage that nobody has to control.
#[derive(Clone, Copy, Debug)]
pub struct AlwaysOn;

impl Regulator for AlwaysOn {
    fn is_enabled(&self) -> bool {
        true
    }

    fn set_enabled(&self, _is_enabled: bool) -> Result {
        Ok(())
    }

    fn set_voltage(&self, _microvolts: u32) -> Result {
        Ok(())
    }
}
