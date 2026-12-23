// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The driver for the PWM controller of the Tegra X1.

use core::fmt;

use ams_dd::DeviceCode;
use ams_ddsf::{AccessMode, Device, Session, SessionCount};
use ams_os::Mutex;
use ams_pcv::{ClockHz, Module, ModuleControl};
use ams_reg::{Register, Registers};
use ams_results::{Result, ddsf, pwm};
use ams_tegra::Switch;
use ams_tegra::pwm::{PWM_CSR_ENB, PWM_CSR_PFM, PWM_CSR_PWM, Pwm, channel_csr};
use ams_util::TimeSpan;

use crate::{Channel, device_code};

const CLOCK_RATE: ClockHz = 45_333_333;
const DEFAULT_PERIOD: TimeSpan = TimeSpan::from_millis(10);
const NANOS_PER_SECOND: i64 = 1_000_000_000;

/// The steps in one period.
const MAX_DUTY: i32 = 0x100;

/// The channels that something is connected to, and their numbers in the controller.
#[doc(alias = "SupportedChannels")]
const CHANNELS: [(DeviceCode, usize); 2] =
    [(device_code::LCD_BACKLIGHT, 0), (device_code::CPU_FAN, 1)];

/// The controller, which has power until this is dropped.
#[doc(alias = "PwmDriverImpl")]
#[doc(alias = "IPwmDriver")]
pub struct Driver<R, P: ModuleControl> {
    registers: R,
    power: P,
    channels: [ChannelState; CHANNELS.len()],
}

struct ChannelState {
    sessions: SessionCount,
    /// Whoever changes the register has to lock this. It has the value for [`Driver::resume`].
    suspended: Mutex<u32>,
}

impl<R: Registers<Pwm>, P: ModuleControl> Driver<R, P> {
    /// Resets the controller and starts its clock.
    #[doc(alias = "InitializeDriver")]
    pub fn new(registers: R, power: P) -> Result<Self> {
        let driver = Self {
            registers,
            power,
            channels: [const {
                ChannelState {
                    sessions: SessionCount::new(),
                    suspended: Mutex::new(0),
                }
            }; CHANNELS.len()],
        };
        driver.power_on()?;
        Ok(driver)
    }

    fn power_on(&self) -> Result {
        self.power.set_reset(Module::Pwm, true)?;
        self.power.set_clock_enabled(Module::Pwm, true)?;
        self.power.set_clock_rate(Module::Pwm, CLOCK_RATE)?;
        self.power.set_reset(Module::Pwm, false)
    }

    /// Opens a channel. For the first session it becomes disabled, with a period of 10 ms and
    /// without pulses.
    ///
    /// Fails with [`DEVICE_CODE_NOT_FOUND`](ddsf::DEVICE_CODE_NOT_FOUND) if there is no such channel.
    #[doc(alias = "OpenSession")]
    pub fn open_channel(&self, code: DeviceCode) -> Result<ChannelSession<'_, R>> {
        let index = CHANNELS
            .iter()
            .position(|(device_code, _)| *device_code == code)
            .ok_or(ddsf::DEVICE_CODE_NOT_FOUND)?;
        let channel = DrivenChannel {
            registers: &self.registers,
            state: &self.channels[index],
            csr: channel_csr(CHANNELS[index].1),
        };
        Session::open(channel, AccessMode::READ_WRITE).map(ChannelSession)
    }

    /// Disables all channels before the console sleeps.
    #[doc(alias = "Suspend")]
    pub fn suspend(&self) -> Result {
        for (channel, (_, number)) in self.channels.iter().zip(CHANNELS) {
            let mut suspended = channel.suspended.lock();
            *suspended = self.registers.read(channel_csr(number));
            self.registers
                .modify(channel_csr(number), PWM_CSR_ENB.value(Switch::Disable));
        }
        self.power.set_clock_enabled(Module::Pwm, false)
    }

    /// Restores what [`Self::suspend`] saved.
    #[doc(alias = "Resume")]
    pub fn resume(&self) -> Result {
        self.power_on()?;
        for (channel, (_, number)) in self.channels.iter().zip(CHANNELS) {
            let suspended = channel.suspended.lock();
            self.registers.write(channel_csr(number), *suspended);
        }
        Ok(())
    }
}

impl<R, P: ModuleControl> Drop for Driver<R, P> {
    #[doc(alias = "FinalizeDriver")]
    fn drop(&mut self) {
        let _ = self.power.set_clock_enabled(Module::Pwm, false);
        let _ = self.power.set_reset(Module::Pwm, true);
    }
}

impl<R, P: ModuleControl> fmt::Debug for Driver<R, P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Driver").finish_non_exhaustive()
    }
}

struct DrivenChannel<'a, R> {
    registers: &'a R,
    state: &'a ChannelState,
    csr: Register<Pwm>,
}

impl<R: Registers<Pwm>> DrivenChannel<'_, R> {
    fn set_enabled(&self, is_enabled: bool) {
        let state = match is_enabled {
            true => Switch::Enable,
            false => Switch::Disable,
        };
        let _lock = self.state.suspended.lock();
        self.registers.modify(self.csr, PWM_CSR_ENB.value(state));
    }

    fn set_duty(&self, duty: i32) -> Result {
        if !(0..=MAX_DUTY).contains(&duty) {
            return Err(pwm::INVALID_ARGUMENT);
        }
        let _lock = self.state.suspended.lock();
        self.registers
            .modify(self.csr, PWM_CSR_PWM.raw_value(duty as u32));
        Ok(())
    }

    fn duty(&self) -> i32 {
        self.registers.get(self.csr, PWM_CSR_PWM) as i32
    }

    fn set_period(&self, period: TimeSpan) -> Result {
        let nanos = period.as_nanos();
        if nanos <= 0 {
            return Err(pwm::INVALID_ARGUMENT);
        }
        let hz = divide_rounded(NANOS_PER_SECOND, nanos);
        if hz == 0 {
            return Err(pwm::INVALID_ARGUMENT);
        }
        let divisor = divide_rounded(CLOCK_RATE.into(), hz * i64::from(MAX_DUTY));
        let last_step = (divisor - 1).clamp(0, 0x1FFF);
        let _lock = self.state.suspended.lock();
        self.registers
            .modify(self.csr, PWM_CSR_PFM.raw_value(last_step as u32));
        Ok(())
    }
}

/// Neither number may be negative.
fn divide_rounded(dividend: i64, divisor: i64) -> i64 {
    (dividend + divisor / 2) / divisor
}

impl<R: Registers<Pwm>> Device for DrivenChannel<'_, R> {
    fn sessions(&self) -> &SessionCount {
        &self.state.sessions
    }

    fn power_on(&self) -> Result {
        self.set_enabled(false);
        self.set_duty(0)?;
        self.set_period(DEFAULT_PERIOD)
    }
}

/// An open channel of a [`Driver`].
#[derive(Debug)]
#[doc(alias = "ChannelSessionImpl")]
#[doc(alias = "IPwmDevice")]
pub struct ChannelSession<'a, R: Registers<Pwm>>(Session<DrivenChannel<'a, R>>);

impl<R: Registers<Pwm>> Channel for ChannelSession<'_, R> {
    fn period(&self) -> Result<TimeSpan> {
        let channel = self.0.device();
        let steps = i64::from(channel.registers.get(channel.csr, PWM_CSR_PFM)) + 1;
        let hz = divide_rounded(CLOCK_RATE.into(), steps * i64::from(MAX_DUTY));
        Ok(TimeSpan::from_nanos(divide_rounded(NANOS_PER_SECOND, hz)))
    }

    fn set_period(&self, period: TimeSpan) -> Result {
        self.0.device().set_period(period)
    }

    fn duty(&self) -> Result<i32> {
        Ok(self.0.device().duty())
    }

    fn set_duty(&self, duty: i32) -> Result {
        self.0.device().set_duty(duty)
    }

    fn is_enabled(&self) -> Result<bool> {
        let channel = self.0.device();
        Ok(channel
            .registers
            .has(channel.csr, PWM_CSR_ENB.value(Switch::Enable)))
    }

    fn set_enabled(&self, is_enabled: bool) -> Result {
        self.0.device().set_enabled(is_enabled);
        Ok(())
    }

    fn scale(&self) -> Result<f64> {
        Ok(f64::from(self.0.device().duty()) * 100.0 / f64::from(MAX_DUTY))
    }

    fn set_scale(&self, percent: f64) -> Result {
        let duty = percent * f64::from(MAX_DUTY) / 100.0 + 0.5;
        self.0.device().set_duty(duty as i32)
    }
}

#[cfg(target_os = "horizon")]
#[allow(unsafe_code)]
mod console {
    use ams_pcv::ModuleControl;
    use ams_reg::Mmio;
    use ams_results::Result;
    use ams_tegra::pwm::Pwm;

    use super::Driver;

    impl<P: ModuleControl> Driver<Mmio<Pwm>, P> {
        /// Takes the controller of this console.
        #[doc(alias = "InitializePwmDriver")]
        #[doc(alias = "pwm::driver::board::Initialize")]
        pub fn open(power: P) -> Result<Self> {
            // SAFETY: This is the PWM controller, which does not access memory.
            let registers = unsafe { ams_dd_user::map_registers(0x7000_A000) };
            Self::new(registers, power)
        }
    }
}
