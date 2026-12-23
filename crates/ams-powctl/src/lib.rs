// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The battery and the charger of the console.
//!
//! [`Charger`] and [`Battery`] use a chip through any [`Device`](ams_i2c::Device) of the I2C bus.
//! The rules for charging are in [`ChargeParameters`], and a [`ChargeArbiter`] chooses one of them.
//!
//! Upstream prepares the charger before the battery.

#![no_std]
#![forbid(unsafe_code)]

mod arbiter;
mod battery;
mod charge_parameters;
mod charge_parameters_tables;
mod charger;
mod custom_parameters;
mod custom_parameters_tables;
mod percentage;
mod retry;
mod types;

pub use arbiter::ChargeArbiter;
pub use battery::{Battery, InternalState};
pub use charge_parameters::{ChargeParameters, ChargeParametersRule, Limits, UnknownParameterX};
pub use charger::Charger;
pub use percentage::{
    MAX_DISPLAY_PERCENTAGE, MAX_RAW_DEFAULT_PERCENTAGE, MIN_DISPLAY_PERCENTAGE,
    MIN_RAW_DEFAULT_PERCENTAGE, MIN_RAW_THRESHOLD_PERCENTAGE, display_percentage,
    display_percentage_between,
};
pub use retry::retry;
pub use types::{
    BatteryTemperatureLevel, ChargeCurrentState, ChargerConfiguration, ChargerStatus, PowerState,
};

/// The device codes of the chips.
pub mod device_code {
    use ams_dd::DeviceCode;

    /// The fuel gauge.
    #[doc(alias = "DeviceCode_Max17050")]
    pub const MAX17050: DeviceCode = ams_i2c::device_code::MAX17050;

    /// The charger.
    #[doc(alias = "DeviceCode_Bq24193")]
    pub const BQ24193: DeviceCode = ams_i2c::device_code::BQ24193;
}
