// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum ChargerStatus {
    Charging = 1,
    NotCharging = 3,
    /// The battery is full.
    ChargeTerminationDone = 4,
}

/// The direction in which the charger moves energy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum ChargerConfiguration {
    ChargeDisable = 1,
    ChargeBattery = 2,
    /// The battery supplies the USB port.
    Otg = 3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum ChargeCurrentState {
    Unknown = 0,
    NotCharging = 1,
    /// Charging with a fifth of the current limit.
    ChargingForce20Percent = 2,
    Charging = 3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum BatteryTemperatureLevel {
    TooLow = 0,
    Low = 1,
    Medium = 2,
    High = 3,
    TooHigh = 4,
}

/// What the console does while the battery charges.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum PowerState {
    FullAwake = 0,
    MinimumAwake = 1,
    SleepCharge = 2,
    SleepDischarge = 3,
    ShutdownChargeMain = 4,
}
