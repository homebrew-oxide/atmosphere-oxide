// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The accesses of the driver to fake registers. The numbers are from upstream's code.

use std::cell::RefCell;

use ams_exo_mock::Bus;
use ams_pcv::{ClockHz, Module, ModuleControl};
use ams_pwm::driver::Driver;
use ams_pwm::{Channel, ChannelName, device_code};
use ams_results::{Result, ddsf, pwm};
use ams_tegra::pwm::Pwm;
use ams_util::TimeSpan;

#[derive(Debug, PartialEq)]
enum Call {
    Reset(bool),
    Clock(bool),
    Rate(ClockHz),
}

const POWER_ON: [Call; 4] = [
    Call::Reset(true),
    Call::Clock(true),
    Call::Rate(45_333_333),
    Call::Reset(false),
];

#[derive(Default)]
struct Power(RefCell<Vec<Call>>);

impl Power {
    fn add(&self, module: Module, call: Call) -> Result {
        assert_eq!(module, Module::Pwm);
        self.0.borrow_mut().push(call);
        Ok(())
    }
}

impl ModuleControl for &Power {
    fn set_clock_enabled(&self, module: Module, is_enabled: bool) -> Result {
        self.add(module, Call::Clock(is_enabled))
    }

    fn set_clock_rate(&self, module: Module, rate: ClockHz) -> Result {
        self.add(module, Call::Rate(rate))
    }

    fn set_reset(&self, module: Module, is_asserted: bool) -> Result {
        self.add(module, Call::Reset(is_asserted))
    }
}

/// Runs a test with the driver and a function that returns the written values.
fn with_driver(test: impl FnOnce(&Driver<ams_exo_mock::Block<Pwm>, &Power>, &Bus, &Power)) {
    let (bus, power) = (Bus::new(), Power::default());
    let driver = Driver::new(bus.block("pwm"), &power).unwrap();
    assert_eq!(power.0.take(), POWER_ON);
    test(&driver, &bus, &power);
    drop(driver);
    assert_eq!(power.0.take(), [Call::Clock(false), Call::Reset(true)]);
}

#[test]
fn first_session_resets_the_channel() {
    with_driver(|driver, bus, _| {
        let fan = driver.open_channel(device_code::CPU_FAN).unwrap();
        let writes = [("pwm", 0x10, 0), ("pwm", 0x10, 0), ("pwm", 0x10, 0x6EA)];
        assert_eq!(bus.take_writes(), writes);
        fan.set_enabled(true).unwrap();
        assert_eq!(fan.is_enabled(), Ok(true));
        bus.take();
        let second = driver.open_channel(device_code::CPU_FAN).unwrap();
        assert!(bus.take().is_empty());
        drop((fan, second));
        assert!(bus.take().is_empty());

        let missing = driver.open_channel(device_code::BLINK_LED);
        assert_eq!(missing.unwrap_err(), ddsf::DEVICE_CODE_NOT_FOUND);
    });
}

#[test]
fn periods_are_rounded() {
    with_driver(|driver, bus, _| {
        let light = driver.open_channel(device_code::LCD_BACKLIGHT).unwrap();
        let cases = [
            (1, 0, 5647),
            (1000, 0, 5647),
            (44_444, 7, 45_177),
            (123_456, 0x15, 124_239),
            (1_000_000, 0xB0, 1_000_000),
            (20_000_000, 0xDD5, 20_000_000),
            (46_000_000, 0x1F70, 45_454_545),
            (2_000_000_000, 0x1FFF, 45_454_545),
        ];
        for (nanos, register, actual) in cases {
            bus.take();
            light.set_period(TimeSpan::from_nanos(nanos)).unwrap();
            assert_eq!(bus.take_writes(), [("pwm", 0, register)]);
            assert_eq!(light.period(), Ok(TimeSpan::from_nanos(actual)));
        }
        bus.take();
        for nanos in [i64::MIN, -1, 0, 2_000_000_001, i64::MAX] {
            let period = TimeSpan::from_nanos(nanos);
            assert_eq!(light.set_period(period), Err(pwm::INVALID_ARGUMENT));
        }
        assert!(bus.take().is_empty());
    });
}

#[test]
fn duty_and_scale_are_the_same_field() {
    with_driver(|driver, bus, _| {
        let light = driver.open_channel(device_code::LCD_BACKLIGHT).unwrap();
        light.set_enabled(true).unwrap();
        bus.take();
        for (duty, scale) in [(0, 0.0), (1, 0.390625), (255, 99.609375), (256, 100.0)] {
            light.set_duty(duty).unwrap();
            let expected = 0x8000_06EA | (duty as u32) << 16;
            assert_eq!(bus.take_writes(), [("pwm", 0, expected)]);
            assert_eq!(light.scale(), Ok(scale));
        }
        let scales = [
            (-0.3, 0),
            (0.19, 0),
            (0.2, 1),
            (33.3, 85),
            (99.9, 256),
            (100.1, 256),
        ];
        for (scale, duty) in scales {
            light.set_scale(scale).unwrap();
            assert_eq!(light.duty(), Ok(duty));
        }
        for duty in [-1, 257, i32::MAX] {
            assert_eq!(light.set_duty(duty), Err(pwm::INVALID_ARGUMENT));
        }
        for scale in [-1.0, 100.2, 1e300] {
            assert_eq!(light.set_scale(scale), Err(pwm::INVALID_ARGUMENT));
        }
        assert_eq!(light.duty(), Ok(256));
    });
}

#[test]
fn sleep_restores_the_channels() {
    with_driver(|driver, bus, power| {
        let light = driver.open_channel(device_code::LCD_BACKLIGHT).unwrap();
        light.set_enabled(true).unwrap();
        bus.take();
        driver.suspend().unwrap();
        assert_eq!(bus.take_writes(), [("pwm", 0, 0x6EA), ("pwm", 0x10, 0)]);
        assert_eq!(power.0.take(), [Call::Clock(false)]);
        driver.resume().unwrap();
        let writes = [("pwm", 0, 0x8000_06EA), ("pwm", 0x10, 0)];
        assert_eq!(bus.take_writes(), writes);
        assert_eq!(power.0.take(), POWER_ON);
    });
}

#[test]
fn names_convert_both_ways() {
    for name in (0..4).map(|number| ChannelName::from_raw(number).unwrap()) {
        let code = name.device_code();
        assert_eq!(code.is_none(), name == ChannelName::Invalid);
        assert!(code.is_none_or(|code| ChannelName::from_device_code(code) == Some(name)));
    }
    assert_eq!(ChannelName::from_raw(4), None);
}
