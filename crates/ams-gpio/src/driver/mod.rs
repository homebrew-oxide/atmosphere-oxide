// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The driver for the GPIO controllers of the Tegra X1.
//!
//! Like upstream, it has no interrupts, no debouncing and no support for sleep.
//!
//! ```
//! use ams_ddsf::AccessMode;
//! use ams_gpio::driver::Driver;
//! use ams_gpio::{Direction, Pad, Value, device_code};
//! # use ams_reg::Registers;
//! # use ams_tegra::gpio::Gpio;
//!
//! # fn example(registers: impl Registers<Gpio>) -> ams_results::Result {
//! let driver = Driver::new(registers); // On the console: Driver::open()
//! let pad = driver.open_pad(device_code::POW_SD_EN, AccessMode::READ_WRITE)?;
//! pad.set_direction(Direction::Output)?;
//! pad.set_value(Value::High)?;
//! # Ok(())
//! # }
//! ```

mod initial_config;
mod initial_config_tables;
mod pads;
mod pins;

use core::fmt;

use ams_dd::DeviceCode;
use ams_ddsf::{AccessMode, Device, Session, SessionCount};
use ams_reg::Registers;
use ams_results::{Result, ddsf, gpio};
use ams_tegra::gpio::{Gpio, Pin};

pub use initial_config::{set_initial_pad_config, set_initial_wake_config};
pub use pads::{PADS, PadInfo};

use crate::{Direction, InterruptMode, Pad, Value};

/// The controllers with the sessions of all pads.
#[doc(alias = "DriverImpl")]
#[doc(alias = "IGpioDriver")]
pub struct Driver<R> {
    registers: R,
    sessions: [SessionCount; PADS.len()],
}

impl<R: Registers<Gpio>> Driver<R> {
    pub const fn new(registers: R) -> Self {
        Self {
            registers,
            sessions: [const { SessionCount::new() }; PADS.len()],
        }
    }

    /// Opens a pad. The first session takes the pin away from its special function.
    ///
    /// The session can neither read nor write if `access_mode` has something else than
    /// [`AccessMode::READ_WRITE`] in it.
    ///
    /// Fails with [`DEVICE_CODE_NOT_FOUND`](ddsf::DEVICE_CODE_NOT_FOUND) if there is no such pad, and
    /// with [`DEVICE_NOT_FOUND`](gpio::DEVICE_NOT_FOUND) if it has no pin.
    #[doc(alias = "OpenSession")]
    pub fn open_pad(&self, code: DeviceCode, access_mode: AccessMode) -> Result<PadSession<'_, R>> {
        let index = PADS
            .iter()
            .position(|pad| pad.device_code == code)
            .ok_or(ddsf::DEVICE_CODE_NOT_FOUND)?;
        let access_mode = if AccessMode::READ_WRITE.contains(access_mode) {
            access_mode
        } else {
            AccessMode::empty()
        };
        let pin = PADS[index].pin.ok_or(gpio::DEVICE_NOT_FOUND)?;
        let open = |access_mode| {
            let pad = DrivenPad {
                registers: &self.registers,
                sessions: &self.sessions[index],
                pin,
            };
            Session::open(pad, access_mode)
        };
        let session = match open(access_mode) {
            Err(ddsf::ACCESS_MODE_DENIED) => open(access_mode | AccessMode::SHARED),
            result => result,
        }?;
        Ok(PadSession(session))
    }
}

impl<R> fmt::Debug for Driver<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Driver").finish_non_exhaustive()
    }
}

struct DrivenPad<'a, R> {
    registers: &'a R,
    sessions: &'a SessionCount,
    pin: Pin,
}

impl<R: Registers<Gpio>> Device for DrivenPad<'_, R> {
    const EXCLUSIVE_WRITE: bool = true;

    fn sessions(&self) -> &SessionCount {
        self.sessions
    }

    #[doc(alias = "InitializePad")]
    fn power_on(&self) -> Result {
        pins::configure(self.registers, self.pin);
        Ok(())
    }
}

/// An open pad of a [`Driver`].
#[derive(Debug)]
#[doc(alias = "GpioPadSession")]
#[doc(alias = "PadSessionImpl")]
pub struct PadSession<'a, R: Registers<Gpio>>(Session<DrivenPad<'a, R>>);

impl<R: Registers<Gpio>> PadSession<'_, R> {
    fn for_access(&self, access_mode: AccessMode) -> Result<(&R, Pin)> {
        self.0.check_access(access_mode)?;
        let pad = self.0.device();
        Ok((pad.registers, pad.pin))
    }

    #[doc(alias = "GetInterruptMode")]
    pub fn interrupt_mode(&self) -> Result<InterruptMode> {
        let (registers, pin) = self.for_access(AccessMode::READ)?;
        Ok(pins::interrupt_mode(registers, pin))
    }

    #[doc(alias = "SetInterruptMode")]
    pub fn set_interrupt_mode(&self, mode: InterruptMode) -> Result {
        let (registers, pin) = self.for_access(AccessMode::WRITE)?;
        pins::set_interrupt_mode(registers, pin, mode);
        Ok(())
    }
}

/// Fails with [`PERMISSION_DENIED`](ddsf::PERMISSION_DENIED) if the session was not opened for this.
impl<R: Registers<Gpio>> Pad for PadSession<'_, R> {
    fn direction(&self) -> Result<Direction> {
        let (registers, pin) = self.for_access(AccessMode::READ)?;
        Ok(pins::direction(registers, pin))
    }

    fn set_direction(&self, direction: Direction) -> Result {
        let (registers, pin) = self.for_access(AccessMode::WRITE)?;
        pins::set_direction(registers, pin, direction);
        Ok(())
    }

    fn value(&self) -> Result<Value> {
        let (registers, pin) = self.for_access(AccessMode::READ)?;
        Ok(pins::value(registers, pin))
    }

    fn set_value(&self, value: Value) -> Result {
        let (registers, pin) = self.for_access(AccessMode::WRITE)?;
        pins::set_value(registers, pin, value);
        Ok(())
    }
}

#[cfg(target_os = "horizon")]
#[allow(unsafe_code)]
mod console {
    use ams_reg::Mmio;
    use ams_tegra::gpio::Gpio;

    use super::Driver;

    /// Returns the registers of this console.
    pub fn registers() -> Mmio<Gpio> {
        // SAFETY: These are the GPIO controllers, and pins do not access memory.
        unsafe { ams_dd_user::map_registers(0x6000_D000) }
    }

    impl Driver<Mmio<Gpio>> {
        /// Takes the controllers of this console.
        #[doc(alias = "gpio::driver::board::Initialize")]
        pub fn open() -> Self {
            Self::new(registers())
        }
    }
}

#[cfg(target_os = "horizon")]
pub use console::registers;
