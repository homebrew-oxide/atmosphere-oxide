// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What device drivers need from the control of clocks, resets and voltages.
//!
//! The control has three interfaces for that, and each one is a trait here. The startup program
//! implements them with registers, because it runs before the services exist.

#![no_std]
#![forbid(unsafe_code)]

mod module;

use ams_dd::DeviceCode;
use ams_results::Result;

pub use module::Module;

/// A frequency in Hz.
pub type ClockHz = u32;

/// A voltage in microvolts.
pub type MicroVolt = i32;

/// A temperature in thousandths of a degree Celsius.
pub type MilliC = i32;

/// Clocks and resets by the number of the module, which is the older interface.
#[doc(alias = "pcv")]
pub trait ModuleControl {
    #[doc(alias = "SetClockEnabled")]
    fn set_clock_enabled(&self, module: Module, is_enabled: bool) -> Result;

    #[doc(alias = "SetClockRate")]
    fn set_clock_rate(&self, module: Module, rate: ClockHz) -> Result;

    #[doc(alias = "SetReset")]
    fn set_reset(&self, module: Module, is_asserted: bool) -> Result;
}

/// Clocks and resets of devices.
#[doc(alias = "clkrst")]
pub trait ClockControl {
    type Clock: Clock;

    #[doc(alias = "OpenSession")]
    fn open_clock(&self, device: DeviceCode) -> Result<Self::Clock>;
}

/// The clock and the reset of one device. Upstream's functions have no results either.
#[doc(alias = "ClkRstSession")]
pub trait Clock {
    #[doc(alias = "SetResetAsserted")]
    #[doc(alias = "SetResetDeasserted")]
    fn set_reset(&self, is_asserted: bool);

    /// Sets the rate and starts the clock.
    #[doc(alias = "SetClockRate")]
    fn set_rate(&self, rate: ClockHz);

    #[doc(alias = "SetClockDisabled")]
    fn disable(&self);
}

/// Voltages of devices.
#[doc(alias = "regulator")]
pub trait VoltageControl {
    type Regulator: Regulator;

    /// Fails with [`DEVICE_CODE_NOT_FOUND`](ams_results::ddsf::DEVICE_CODE_NOT_FOUND) if the device
    /// has no voltage of its own.
    #[doc(alias = "OpenSession")]
    fn open_regulator(&self, device: DeviceCode) -> Result<Self::Regulator>;
}

/// The voltage of one device.
#[doc(alias = "RegulatorSession")]
pub trait Regulator {
    #[doc(alias = "GetVoltageEnabled")]
    fn is_enabled(&self) -> bool;

    #[doc(alias = "SetVoltageEnabled")]
    fn set_enabled(&self, is_enabled: bool) -> Result;

    #[doc(alias = "SetVoltageValue")]
    fn set_voltage(&self, microvolts: u32) -> Result;
}
