// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The power chips on the fifth I2C bus.

use ams_util::Timer;

use crate::fuse::SocType;
use crate::i2c::I2cBus;

/// The chip that powers the application cores.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Regulator {
    EristaMax77621 = 0,
    MarikoMax77812A = 1,
    MarikoMax77812B = 2,
}

const MAX77620: u8 = 0x3C;
const MAX77621: u8 = 0x1B;
const MAX77812_A: u8 = 0x31;
const MAX77812_B: u8 = 0x33;

// Upstream has no data sheet for the MAX77620, but the MAX77863 is close to it.
mod max77620 {
    pub const CNFG_BBC: u8 = 0x04;
    pub const ON_OFF_STAT: u8 = 0x15;
    pub const SD0: u8 = 0x16;
    pub const SD1: u8 = 0x17;
    pub const CNFG2_SD: u8 = 0x22;
    pub const CNFG1_LDO8: u8 = 0x33;
    pub const GPIO0: u8 = 0x36;
    pub const AME_GPIO: u8 = 0x40;
    pub const ON_OFF_CNFG1: u8 = 0x41;
    pub const ON_OFF_CNFG2: u8 = 0x42;
    pub const CNFG_FPS0: u8 = 0x43;
    pub const CNFG_FPS1: u8 = 0x44;
    pub const CNFG_FPS2: u8 = 0x45;
    pub const FPS_LDO4: u8 = 0x4A;
    pub const FPS_LDO8: u8 = 0x4E;
    pub const FPS_SD0: u8 = 0x4F;
    pub const FPS_SD1: u8 = 0x50;
    pub const FPS_SD3: u8 = 0x52;
    pub const FPS_GPIO3: u8 = 0x56;

    pub const ON_OFF_STAT_AC_OK: u8 = 1 << 1;
    pub const ON_OFF_STAT_POWER_BUTTON: u8 = 1 << 2;

    pub const GPIO_DRIVE_PUSH_PULL: u8 = 1 << 0;
    pub const GPIO_OUTPUT_HIGH: u8 = 1 << 3;

    pub const ON_OFF_CNFG1_SLEEP_ENABLE: u8 = 1 << 2;
    pub const ON_OFF_CNFG1_SOFT_RESET: u8 = 1 << 7;
    pub const ON_OFF_CNFG2_WAKE_AFTER_SOFT_RESET: u8 = 1 << 7;
}

mod max77621 {
    pub const VOUT: u8 = 0x00;
    pub const VOUT_DVC: u8 = 0x01;
    pub const CONTROL1: u8 = 0x02;
    pub const CONTROL2: u8 = 0x03;

    pub const VOUT_ENABLE: u8 = 1 << 7;
    pub const VOUT_0_95V: u8 = 0x37;

    pub const ACTIVE_DISCHARGE_ENABLE: u8 = 1 << 4;
    pub const FALLING_SLEW_RATE_ENABLE: u8 = 1 << 5;
    pub const REMOTE_SENSE_ENABLE: u8 = 1 << 7;

    pub const INDUCTOR_NOMINAL: u8 = 1;
    pub const WATCHDOG_ENABLE: u8 = 1 << 6;
    pub const JUNCTION_120_DEGREES: u8 = 1 << 7;
}

/// <https://datasheets.maximintegrated.com/en/ds/MAX77812.pdf>
mod max77812 {
    pub const EN_CTRL: u8 = 0x06;
    pub const M4_VOUT: u8 = 0x26;

    /// Turns on the low power mode of the third master.
    pub const EN_M3_LPM: u8 = 1 << 6;
}

/// The power chips. Nobody can do anything about a transfer that fails, so the
/// methods ignore errors like upstream.
#[derive(Debug)]
#[doc(alias = "pmic")]
pub struct Pmic<I> {
    bus: I,
}

impl<I: I2cBus> Pmic<I> {
    pub const fn new(bus: I) -> Self {
        Self { bus }
    }

    fn write(&self, device: u8, register: u8, value: u8) {
        let _ = self.bus.send_byte(device, register, value);
    }

    /// Changes a register if the chip answers.
    fn update(&self, device: u8, register: u8, change: impl FnOnce(u8) -> u8) {
        let mut value = [0];
        if self.bus.query(device, register, &mut value).is_ok() {
            self.write(device, register, change(value[0]));
        }
    }

    /// Turns on the supply of the cores after a wake up.
    #[doc(alias = "SetEnBit")]
    pub fn set_enable_bit(&self, regulator: Regulator) {
        match regulator {
            Regulator::EristaMax77621 => {
                self.write(MAX77621, max77621::VOUT, max77621::VOUT_ENABLE);
            }
            Regulator::MarikoMax77812A => {
                self.write(MAX77812_A, max77812::EN_CTRL, max77812::EN_M3_LPM);
            }
            Regulator::MarikoMax77812B => {
                self.write(MAX77812_B, max77812::EN_CTRL, max77812::EN_M3_LPM);
            }
        }
    }

    #[doc(alias = "EnableVddCpu")]
    pub fn enable_vdd_cpu(&self, regulator: Regulator) {
        let device = match regulator {
            Regulator::EristaMax77621 => return self.enable_vdd_cpu_erista(),
            Regulator::MarikoMax77812A => MAX77812_A,
            Regulator::MarikoMax77812B => MAX77812_B,
        };
        self.update(device, max77812::EN_CTRL, |control| {
            control | max77812::EN_M3_LPM
        });
        self.write(device, max77812::M4_VOUT, 110);
    }

    fn enable_vdd_cpu_erista(&self) {
        const GPIO: u8 = 5;
        self.update(MAX77620, max77620::AME_GPIO, |alternate| {
            alternate & !(1 << GPIO)
        });
        self.write(
            MAX77620,
            max77620::GPIO0 + GPIO,
            max77620::GPIO_DRIVE_PUSH_PULL | max77620::GPIO_OUTPUT_HIGH,
        );

        self.write(
            MAX77621,
            max77621::CONTROL1,
            max77621::ACTIVE_DISCHARGE_ENABLE
                | max77621::FALLING_SLEW_RATE_ENABLE
                | max77621::REMOTE_SENSE_ENABLE,
        );
        self.write(
            MAX77621,
            max77621::CONTROL2,
            max77621::JUNCTION_120_DEGREES | max77621::WATCHDOG_ENABLE | max77621::INDUCTOR_NOMINAL,
        );
        let voltage = max77621::VOUT_ENABLE | max77621::VOUT_0_95V;
        self.write(MAX77621, max77621::VOUT, voltage);
        self.write(MAX77621, max77621::VOUT_DVC, voltage);
    }

    #[doc(alias = "DisableVddCpu")]
    pub fn disable_vdd_cpu(&self, regulator: Regulator) {
        let device = match regulator {
            Regulator::EristaMax77621 => return self.write(MAX77621, max77621::VOUT, 0),
            Regulator::MarikoMax77812A => MAX77812_A,
            Regulator::MarikoMax77812B => MAX77812_B,
        };
        self.update(device, max77812::EN_CTRL, |control| {
            control & !max77812::EN_M3_LPM
        });
    }

    #[doc(alias = "EnableSleep")]
    pub fn enable_sleep(&self) {
        let config = self.bus.query_byte(MAX77620, max77620::ON_OFF_CNFG1);
        self.write(
            MAX77620,
            max77620::ON_OFF_CNFG1,
            config | max77620::ON_OFF_CNFG1_SLEEP_ENABLE,
        );
    }

    /// Starts to turn off the console.
    #[doc(alias = "PowerOff")]
    pub fn power_off(&self) {
        self.soft_reset(false);
    }

    /// Turns off or restarts the console.
    ///
    /// # Panics
    ///
    /// Panics if the console still runs after five seconds.
    #[doc(alias = "ShutdownSystem")]
    pub fn shut_down(&self, reboot: bool, timer: &impl Timer) -> ! {
        self.soft_reset(reboot);
        timer.wait_us(5_000_000);
        panic!("shutdown failed");
    }

    #[doc(alias = "ShutdownSystemImpl")]
    fn soft_reset(&self, reboot: bool) {
        let mut config2 = self.bus.query_byte(MAX77620, max77620::ON_OFF_CNFG2);
        if reboot {
            config2 |= max77620::ON_OFF_CNFG2_WAKE_AFTER_SOFT_RESET;
        } else {
            config2 &= !max77620::ON_OFF_CNFG2_WAKE_AFTER_SOFT_RESET;
        }
        self.write(MAX77620, max77620::ON_OFF_CNFG2, config2);

        let config1 = self.bus.query_byte(MAX77620, max77620::ON_OFF_CNFG1);
        self.write(
            MAX77620,
            max77620::ON_OFF_CNFG1,
            config1 | max77620::ON_OFF_CNFG1_SOFT_RESET,
        );
    }

    #[doc(alias = "IsAcOk")]
    pub fn is_charger_connected(&self) -> bool {
        self.status() & max77620::ON_OFF_STAT_AC_OK != 0
    }

    #[doc(alias = "IsPowerButtonPressed")]
    pub fn is_power_button_pressed(&self) -> bool {
        self.status() & max77620::ON_OFF_STAT_POWER_BUTTON != 0
    }

    fn status(&self) -> u8 {
        self.bus.query_byte(MAX77620, max77620::ON_OFF_STAT)
    }

    /// Sets the backup battery, the time to force power off and the order in
    /// which supplies turn on.
    #[doc(alias = "SetSystemSetting")]
    pub fn set_system_settings(&self, soc_type: SocType) {
        self.write(MAX77620, max77620::CNFG_BBC, 0x40);
        self.write(MAX77620, max77620::ON_OFF_CNFG1, 0x58);
        if soc_type == SocType::Erista {
            self.write(MAX77620, max77620::CNFG_FPS0, 0x38);
            self.write(MAX77620, max77620::CNFG_FPS1, 0x3A);
            self.write(MAX77620, max77620::CNFG_FPS2, 0x38);
            self.write(MAX77620, max77620::FPS_LDO4, 0x0F);
            self.write(MAX77620, max77620::FPS_LDO8, 0xC7);
            self.write(MAX77620, max77620::FPS_SD0, 0x4F);
            self.write(MAX77620, max77620::FPS_SD1, 0x29);
            self.write(MAX77620, max77620::FPS_SD3, 0x1B);
            self.write(MAX77620, max77620::FPS_GPIO3, 0x22);
        }
    }

    #[doc(alias = "EnableVddCore")]
    pub fn enable_vdd_core(&self, soc_type: SocType) {
        let millivolts = match soc_type {
            SocType::Erista => 1125,
            _ => 1050,
        };
        self.write(MAX77620, max77620::SD0, voltage_step(millivolts));
    }

    #[doc(alias = "EnableLdo8")]
    pub fn enable_ldo8(&self) {
        self.write(MAX77620, max77620::CNFG1_LDO8, 0xE8);
    }

    #[doc(alias = "EnableVddMemory")]
    pub fn enable_vdd_memory(&self, soc_type: SocType) {
        // This turns off the remote sense of SD1.
        self.write(MAX77620, max77620::CNFG2_SD, 0x05);
        if soc_type == SocType::Erista {
            self.write(MAX77620, max77620::SD1, voltage_step(1100));
        }
    }
}

/// The step converters start at 600 mV and have steps of 12.5 mV.
const fn voltage_step(millivolts: u32) -> u8 {
    ((millivolts - 600) * 1000 / 12500) as u8
}

#[cfg(test)]
mod tests {
    use std::boxed::Box;
    use std::vec::Vec;

    use super::*;
    use crate::i2c::fake::FakeBus;

    fn writes(bus: FakeBus, run: impl FnOnce(&Pmic<&FakeBus>)) -> Vec<(u8, u8, u8)> {
        run(&Pmic::new(&bus));
        bus.writes.take()
    }

    #[test]
    fn core_supply() {
        let bus = FakeBus::with(&[((MAX77620, 0x40), 0xFF)]);
        assert_eq!(
            writes(bus, |pmic| pmic.enable_vdd_cpu(Regulator::EristaMax77621)),
            [
                (0x3C, 0x40, 0xDF),
                (0x3C, 0x3B, 0x09),
                (0x1B, 0x02, 0xB0),
                (0x1B, 0x03, 0xC1),
                (0x1B, 0x00, 0xB7),
                (0x1B, 0x01, 0xB7)
            ]
        );
        let bus = FakeBus::with(&[((MAX77812_B, 6), 1)]);
        assert_eq!(
            writes(bus, |pmic| {
                pmic.enable_vdd_cpu(Regulator::MarikoMax77812B);
                pmic.disable_vdd_cpu(Regulator::MarikoMax77812B);
                pmic.disable_vdd_cpu(Regulator::EristaMax77621);
                pmic.set_enable_bit(Regulator::MarikoMax77812A);
                pmic.set_enable_bit(Regulator::EristaMax77621);
            }),
            [
                (0x33, 0x06, 0x41),
                (0x33, 0x26, 110),
                (0x33, 0x06, 0x01),
                (0x1B, 0x00, 0x00),
                (0x31, 0x06, 0x40),
                (0x1B, 0x00, 0x80)
            ]
        );
    }

    #[test]
    fn keeps_registers_that_it_cannot_read() {
        let bus = FakeBus {
            broken: Some(Box::new(|device| device == MAX77812_A)),
            ..FakeBus::default()
        };
        assert_eq!(
            writes(bus, |pmic| pmic.enable_vdd_cpu(Regulator::MarikoMax77812A)),
            [(0x31, 0x26, 110)]
        );
    }

    #[test]
    fn power_state() {
        let bus = FakeBus::with(&[((MAX77620, 0x41), 0x58), ((MAX77620, 0x42), 0xFF)]);
        assert_eq!(
            writes(bus, |pmic| {
                pmic.enable_sleep();
                pmic.power_off();
                pmic.soft_reset(true);
            }),
            [
                (0x3C, 0x41, 0x5C),
                (0x3C, 0x42, 0x7F),
                (0x3C, 0x41, 0xDC),
                (0x3C, 0x42, 0xFF),
                (0x3C, 0x41, 0xDC)
            ]
        );
        let bus = FakeBus::with(&[((MAX77620, 0x15), 0b100)]);
        let pmic = Pmic::new(&bus);
        assert!(pmic.is_power_button_pressed() && !pmic.is_charger_connected());
    }

    #[test]
    fn voltages() {
        assert_eq!(
            writes(FakeBus::default(), |pmic| {
                pmic.enable_vdd_core(SocType::Erista);
                pmic.enable_vdd_core(SocType::Mariko);
                pmic.enable_vdd_memory(SocType::Mariko);
                pmic.enable_vdd_memory(SocType::Erista);
                pmic.enable_ldo8();
            }),
            [
                (0x3C, 0x16, 42),
                (0x3C, 0x16, 36),
                (0x3C, 0x22, 5),
                (0x3C, 0x22, 5),
                (0x3C, 0x17, 40),
                (0x3C, 0x33, 0xE8)
            ]
        );
        let settings = |soc| writes(FakeBus::default(), |pmic| pmic.set_system_settings(soc));
        assert_eq!(
            settings(SocType::Mariko),
            [(0x3C, 0x04, 0x40), (0x3C, 0x41, 0x58)]
        );
        assert_eq!(settings(SocType::Erista).len(), 11);
    }
}
