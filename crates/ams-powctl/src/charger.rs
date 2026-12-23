// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The BQ24193, which charges the battery and supplies the console.

use core::fmt;

use ams_gpio::{Direction, Pad, Value};
use ams_i2c::Device;
use ams_os::Mutex;
use ams_results::{Result, powctl};
use ams_util::TimeSpan;

use crate::retry::retry;
use crate::{ChargeCurrentState, ChargerConfiguration, ChargerStatus};

/// The addresses of the registers. After these come the faults at 9 and the revision at 10.
mod register {
    pub const INPUT_SOURCE: u8 = 0;
    pub const POWER_ON_CONFIGURATION: u8 = 1;
    pub const CHARGE_CURRENT: u8 = 2;
    pub const PRE_CHARGE_TERMINATION_CURRENT: u8 = 3;
    pub const CHARGE_VOLTAGE: u8 = 4;
    pub const CHARGE_TERMINATION_TIMER: u8 = 5;
    pub const IR_COMPENSATION: u8 = 6;
    pub const SYSTEM_STATUS: u8 = 8;
}

struct Chip<D>(D);

impl<D: Device> Chip<D> {
    fn read(&self, address: u8) -> Result<u8> {
        self.0.read_register(address)
    }

    #[doc(alias = "ReadWriteRegister")]
    fn modify(&self, address: u8, mask: u8, value: u8) -> Result {
        let old = self.read(address)?;
        self.0.write_register(address, old & !mask | value & mask)
    }

    fn set_flag(&self, address: u8, flag: u8, is_set: bool) -> Result {
        self.modify(address, flag, if is_set { flag } else { 0 })
    }

    fn set_fast_charge_current_limit(&self, milliamperes: i32) -> Result {
        let value = steps(milliamperes, 512, 4544, 64) << 2;
        self.modify(register::CHARGE_CURRENT, 0xFC, value)
    }

    #[doc(alias = "SetForce20PercentChargeCurrent")]
    fn set_force_20_percent(&self, is_forced: bool) -> Result {
        self.set_flag(register::CHARGE_CURRENT, 0x01, is_forced)
    }

    fn set_watchdog_seconds(&self, seconds: i64) -> Result {
        let value = match seconds {
            0 => 0x00,
            ..80 => 0x10,
            80..160 => 0x20,
            160.. => 0x30,
        };
        self.modify(register::CHARGE_TERMINATION_TIMER, 0x30, value)
    }

    fn reset_watchdog(&self) -> Result {
        self.set_flag(register::POWER_ON_CONFIGURATION, 0x40, true)
    }

    #[doc(alias = "InitializeSession")]
    fn configure(&self) -> Result {
        self.set_fast_charge_current_limit(512)?;
        self.set_force_20_percent(false)?;
        let pre_charge_limit = steps(128, 128, 2048, 128) << 4;
        self.modify(
            register::PRE_CHARGE_TERMINATION_CURRENT,
            0xF0,
            pre_charge_limit,
        )?;
        let termination_limit = steps(128, 128, 2048, 128);
        self.modify(
            register::PRE_CHARGE_TERMINATION_CURRENT,
            0x0F,
            termination_limit,
        )?;
        let minimum_system_voltage = steps(3000, 3000, 3700, 100) << 1;
        self.modify(
            register::POWER_ON_CONFIGURATION,
            0x0E,
            minimum_system_voltage,
        )?;
        self.set_watchdog_seconds(0)?;
        let safety_timer = 0x08;
        self.set_flag(register::CHARGE_TERMINATION_TIMER, safety_timer, false)?;
        self.reset_watchdog()
    }
}

/// Returns how many steps a value is above `min`, after it was limited to the range.
const fn steps(value: i32, min: i32, max: i32, step: i32) -> u8 {
    let value = if value > max { max } else { value };
    let value = if value < min { min } else { value };
    ((value - min) / step) as u8
}

struct Watchdog {
    is_enabled: bool,
    timeout: TimeSpan,
}

/// The charger with the pin that stops charging.
///
/// Everything that fails is tried again for up to ten seconds, except in [`Self::new`]. Limits
/// outside of what the chip has become the closest one.
#[doc(alias = "Bq24193Driver")]
pub struct Charger<D, P> {
    chip: Mutex<Chip<D>>,
    /// Low while the battery may charge.
    enable: P,
    watchdog: Mutex<Watchdog>,
}

impl<D: Device, P: Pad> Charger<D, P> {
    /// Configures the chip at [`BQ24193`](crate::device_code::BQ24193), with the lowest limits.
    ///
    /// After that, `open_enable_pad` opens
    /// [`BATT_CHG_ENABLE_N`](ams_gpio::device_code::BATT_CHG_ENABLE_N), which becomes an output.
    pub fn new(device: D, open_enable_pad: impl FnOnce() -> Result<P>) -> Result<Self> {
        let chip = Chip(device);
        chip.configure()?;
        let enable = open_enable_pad()?;
        enable.set_direction(Direction::Output)?;
        Ok(Self {
            chip: Mutex::new(chip),
            enable,
            watchdog: Mutex::new(Watchdog {
                is_enabled: false,
                timeout: TimeSpan::ZERO,
            }),
        })
    }

    fn with_chip<T>(&self, action: impl Fn(&Chip<D>) -> Result<T>) -> Result<T> {
        retry(|| action(&self.chip.lock()))
    }

    #[doc(alias = "GetChargerChargeCurrentState")]
    pub fn charge_current_state(&self) -> Result<ChargeCurrentState> {
        if self.enable.value()? == Value::High {
            return Ok(ChargeCurrentState::NotCharging);
        }
        let value = self.with_chip(|chip| chip.read(register::CHARGE_CURRENT))?;
        Ok(match value & 0x01 {
            0 => ChargeCurrentState::Charging,
            _ => ChargeCurrentState::ChargingForce20Percent,
        })
    }

    /// Fails with [`INVALID_ARGUMENT`](powctl::INVALID_ARGUMENT) for
    /// [`ChargeCurrentState::Unknown`].
    #[doc(alias = "SetChargerChargeCurrentState")]
    pub fn set_charge_current_state(&self, state: ChargeCurrentState) -> Result {
        let chip = self.chip.lock();
        let is_forced = match state {
            ChargeCurrentState::NotCharging => return self.enable.set_value(Value::High),
            ChargeCurrentState::ChargingForce20Percent => true,
            ChargeCurrentState::Charging => false,
            ChargeCurrentState::Unknown => return Err(powctl::INVALID_ARGUMENT),
        };
        self.enable.set_value(Value::Low)?;
        retry(|| chip.set_force_20_percent(is_forced))
    }

    /// Returns milliamperes.
    #[doc(alias = "GetChargerFastChargeCurrentLimit")]
    pub fn fast_charge_current_limit(&self) -> Result<i32> {
        let value = self.with_chip(|chip| chip.read(register::CHARGE_CURRENT))?;
        Ok(512 + i32::from(value >> 2) * 64)
    }

    /// Takes 512 to 4544 milliamperes.
    #[doc(alias = "SetChargerFastChargeCurrentLimit")]
    pub fn set_fast_charge_current_limit(&self, milliamperes: i32) -> Result {
        self.with_chip(|chip| chip.set_fast_charge_current_limit(milliamperes))
    }

    /// Returns millivolts.
    #[doc(alias = "GetChargerChargeVoltageLimit")]
    pub fn charge_voltage_limit(&self) -> Result<i32> {
        let value = self.with_chip(|chip| chip.read(register::CHARGE_VOLTAGE))?;
        Ok((3504 + i32::from(value >> 2) * 16).min(4400))
    }

    /// Takes 3504 to 4400 millivolts.
    #[doc(alias = "SetChargerChargeVoltageLimit")]
    pub fn set_charge_voltage_limit(&self, millivolts: i32) -> Result {
        let value = steps(millivolts, 3504, 4400, 16) << 2;
        self.with_chip(|chip| chip.modify(register::CHARGE_VOLTAGE, 0xFC, value))
    }

    #[doc(alias = "SetChargerChargerConfiguration")]
    pub fn set_charger_configuration(&self, configuration: ChargerConfiguration) -> Result {
        let value = match configuration {
            ChargerConfiguration::ChargeDisable => 0x00,
            ChargerConfiguration::ChargeBattery => 0x10,
            ChargerConfiguration::Otg => 0x20,
        };
        self.with_chip(|chip| chip.modify(register::POWER_ON_CONFIGURATION, 0x30, value))
    }

    /// Returns whether the input is disconnected.
    #[doc(alias = "IsChargerHiZEnabled")]
    pub fn is_hi_z_enabled(&self) -> Result<bool> {
        let value = self.with_chip(|chip| chip.read(register::INPUT_SOURCE))?;
        Ok(value & 0x80 != 0)
    }

    #[doc(alias = "SetChargerHiZEnabled")]
    pub fn set_hi_z_enabled(&self, is_enabled: bool) -> Result {
        self.with_chip(|chip| chip.set_flag(register::INPUT_SOURCE, 0x80, is_enabled))
    }

    /// Returns milliamperes.
    #[doc(alias = "GetChargerInputCurrentLimit")]
    pub fn input_current_limit(&self) -> Result<i32> {
        const LIMITS: [i32; 8] = [100, 150, 500, 900, 1200, 1500, 2000, 3000];
        let value = self.with_chip(|chip| chip.read(register::INPUT_SOURCE))?;
        Ok(LIMITS[usize::from(value & 7)])
    }

    /// Takes 100 to 3000 milliamperes and rounds down to one of eight limits.
    #[doc(alias = "SetChargerInputCurrentLimit")]
    pub fn set_input_current_limit(&self, milliamperes: i32) -> Result {
        let value = match milliamperes {
            ..150 => 0,
            150..500 => 1,
            500..900 => 2,
            900..1200 => 3,
            1200..1500 => 4,
            1500..2000 => 5,
            2000..3000 => 6,
            3000.. => 7,
        };
        self.with_chip(|chip| chip.modify(register::INPUT_SOURCE, 0x07, value))
    }

    /// Takes 3880 to 5080 millivolts, below which the charger takes less current.
    #[doc(alias = "SetChargerInputVoltageLimit")]
    pub fn set_input_voltage_limit(&self, millivolts: i32) -> Result {
        let value = steps(millivolts, 3880, 5080, 80) << 3;
        self.with_chip(|chip| chip.modify(register::INPUT_SOURCE, 0x78, value))
    }

    /// Limits what the battery supplies to the USB port. From 1300 milliamperes on this is the
    /// higher one of two limits.
    #[doc(alias = "SetChargerBoostModeCurrentLimit")]
    pub fn set_boost_mode_current_limit(&self, milliamperes: i32) -> Result {
        let is_high = milliamperes >= 1300;
        self.with_chip(|chip| chip.set_flag(register::POWER_ON_CONFIGURATION, 0x01, is_high))
    }

    #[doc(alias = "GetChargerChargerStatus")]
    pub fn charger_status(&self) -> Result<ChargerStatus> {
        let value = self.with_chip(|chip| chip.read(register::SYSTEM_STATUS))?;
        Ok(match value & 0x30 {
            0x00 => ChargerStatus::NotCharging,
            0x30 => ChargerStatus::ChargeTerminationDone,
            _ => ChargerStatus::Charging,
        })
    }

    #[doc(alias = "IsChargerWatchdogTimerEnabled")]
    pub fn is_watchdog_timer_enabled(&self) -> bool {
        self.watchdog.lock().is_enabled
    }

    /// Starts the timer with the timeout of [`Self::set_watchdog_timer_timeout`], or stops it.
    #[doc(alias = "SetChargerWatchdogTimerEnabled")]
    pub fn set_watchdog_timer_enabled(&self, is_enabled: bool) -> Result {
        let mut watchdog = self.watchdog.lock();
        if is_enabled {
            let seconds = watchdog.timeout.as_secs();
            let chip = self.chip.lock();
            retry(|| chip.reset_watchdog())?;
            retry(|| chip.set_watchdog_seconds(seconds))?;
        } else {
            self.with_chip(|chip| chip.set_watchdog_seconds(0))?;
        }
        watchdog.is_enabled = is_enabled;
        Ok(())
    }

    /// Sets the timeout for the next start. The chip has 40, 80 and 160 seconds.
    #[doc(alias = "SetChargerWatchdogTimerTimeout")]
    pub fn set_watchdog_timer_timeout(&self, timeout: TimeSpan) {
        self.watchdog.lock().timeout = timeout;
    }

    #[doc(alias = "ResetChargerWatchdogTimer")]
    pub fn reset_watchdog_timer(&self) -> Result {
        self.with_chip(Chip::reset_watchdog)
    }

    /// Returns the resistance in milliohms between the charger and the battery that it makes up for.
    #[doc(alias = "GetChargerBatteryCompensation")]
    pub fn battery_compensation(&self) -> Result<i32> {
        let value = self.with_chip(|chip| chip.read(register::IR_COMPENSATION))?;
        Ok(i32::from(value >> 5) * 10)
    }

    /// Takes 0 to 70 milliohms.
    #[doc(alias = "SetChargerBatteryCompensation")]
    pub fn set_battery_compensation(&self, milliohms: i32) -> Result {
        let value = steps(milliohms, 0, 70, 10) << 5;
        self.with_chip(|chip| chip.modify(register::IR_COMPENSATION, 0xE0, value))
    }

    /// Returns by how many millivolts the compensation may exceed the voltage limit.
    #[doc(alias = "GetChargerVoltageClamp")]
    pub fn voltage_clamp(&self) -> Result<i32> {
        let value = self.with_chip(|chip| chip.read(register::IR_COMPENSATION))?;
        Ok(i32::from(value >> 2 & 7) * 16)
    }

    /// Takes 0 to 112 millivolts.
    #[doc(alias = "SetChargerVoltageClamp")]
    pub fn set_voltage_clamp(&self, millivolts: i32) -> Result {
        let value = steps(millivolts, 0, 112, 16) << 2;
        self.with_chip(|chip| chip.modify(register::IR_COMPENSATION, 0x1C, value))
    }
}

impl<D, P> fmt::Debug for Charger<D, P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Charger").finish_non_exhaustive()
    }
}
