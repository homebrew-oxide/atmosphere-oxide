// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The MAX17050, which measures the battery.

use core::fmt;

use ams_i2c::Device;
use ams_os::{Mutex, thread};
use ams_results::Result;
use ams_util::TimeSpan;

use crate::custom_parameters::CustomParameters;
use crate::retry::retry;

/// The addresses of the registers.
mod register {
    pub const STATUS: u8 = 0x00;
    pub const V_ALRT_THRESHOLD: u8 = 0x01;
    pub const T_ALRT_THRESHOLD: u8 = 0x02;
    pub const SOC_ALRT_THRESHOLD: u8 = 0x03;
    pub const REM_CAP_REP: u8 = 0x05;
    pub const SOC_REP: u8 = 0x06;
    pub const AGE: u8 = 0x07;
    pub const TEMPERATURE: u8 = 0x08;
    pub const V_CELL: u8 = 0x09;
    pub const CURRENT: u8 = 0x0A;
    pub const AVERAGE_CURRENT: u8 = 0x0B;
    pub const SOC_MIX: u8 = 0x0D;
    pub const REM_CAP_MIX: u8 = 0x0F;
    pub const FULL_CAP: u8 = 0x10;
    pub const Q_RESIDUAL_00: u8 = 0x12;
    pub const FULL_SOC_THR: u8 = 0x13;
    pub const CYCLES: u8 = 0x17;
    pub const DESIGN_CAP: u8 = 0x18;
    pub const AVERAGE_V_CELL: u8 = 0x19;
    pub const MAX_MIN_TEMP: u8 = 0x1A;
    pub const CONFIG: u8 = 0x1D;
    pub const I_CHG_TERM: u8 = 0x1E;
    pub const Q_RESIDUAL_10: u8 = 0x22;
    pub const FULL_CAP_NOM: u8 = 0x23;
    pub const LEARN_CFG: u8 = 0x28;
    pub const FILTER_CFG: u8 = 0x29;
    pub const RELAX_CFG: u8 = 0x2A;
    pub const MISC_CFG: u8 = 0x2B;
    pub const T_GAIN: u8 = 0x2C;
    pub const T_OFF: u8 = 0x2D;
    pub const C_GAIN: u8 = 0x2E;
    pub const C_OFF: u8 = 0x2F;
    pub const Q_RESIDUAL_20: u8 = 0x32;
    pub const FULL_CAP_0: u8 = 0x35;
    pub const I_AVG_EMPTY: u8 = 0x36;
    pub const R_COMP_0: u8 = 0x38;
    pub const TEMP_CO: u8 = 0x39;
    pub const V_EMPTY: u8 = 0x3A;
    pub const SHDN_TIMER: u8 = 0x3F;
    pub const Q_RESIDUAL_30: u8 = 0x42;
    pub const D_Q_ACC: u8 = 0x45;
    pub const D_P_ACC: u8 = 0x46;
    pub const SOC_VF_0: u8 = 0x48;
    pub const QH_0: u8 = 0x4C;
    pub const QH: u8 = 0x4D;
    pub const SOC_VF_ACCESS: u8 = 0x60;
    pub const MODEL_ACCESS_0: u8 = 0x62;
    pub const MODEL_ACCESS_1: u8 = 0x63;
    pub const MODEL_CHR_TBL_START: u8 = 0x80;
    pub const V_FOC_V: u8 = 0xFB;
    pub const SOC_VF: u8 = 0xFF;
}

/// The resistor in ohms through which the chip measures the current.
#[doc(alias = "SenseResistorValue")]
const SENSE_RESISTOR: f64 = 0.005;

/// The part of the measured charge that is one percent.
const PERCENT: f64 = 0.00390625;

const CURRENT_GAIN: f64 = 0.0000610351562;

/// The cycles of a new battery.
const NO_CYCLES: u16 = 0x60;

/// What the chip learned about the battery. It forgets this without power.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InternalState {
    pub rcomp0: u16,
    pub tempco: u16,
    pub fullcap: u16,
    pub cycles: u16,
    pub fullcapnom: u16,
    pub iavgempty: u16,
    pub qresidual00: u16,
    pub qresidual10: u16,
    pub qresidual20: u16,
    pub qresidual30: u16,
}

struct Chip<D>(D);

impl<D: Device> Chip<D> {
    fn read(&self, address: u8) -> Result<u16> {
        self.0.read_register(address)
    }

    fn write(&self, address: u8, value: u16) -> Result {
        self.0.write_register(address, value)
    }

    #[doc(alias = "ReadWriteRegister")]
    fn modify(&self, address: u8, mask: u16, value: u16) -> Result {
        let old = self.read(address)?;
        self.write(address, old & !mask | value & mask)
    }

    /// Writes a value until the chip keeps it.
    #[doc(alias = "WriteValidateRegister")]
    fn write_validated(&self, address: u8, value: u16) -> Result {
        loop {
            self.write(address, value)?;
            thread::sleep(TimeSpan::from_millis(3));
            if self.read(address)? == value {
                return Ok(());
            }
        }
    }

    fn read_fraction(&self, address: u8) -> Result<f64> {
        Ok(f64::from(self.read(address)?) * PERCENT)
    }

    fn read_cell_voltage(&self, address: u8) -> Result<i32> {
        Ok(625 * i32::from(self.read(address)? >> 3) / 1000)
    }

    fn read_capacity(&self, address: u8) -> Result<f64> {
        let gain = self.read(register::C_GAIN)?;
        let capacity = f64::from(self.read(address)?) * 0.005 / SENSE_RESISTOR;
        Ok(capacity / (f64::from(gain) * CURRENT_GAIN))
    }

    fn read_current(&self, address: u8) -> Result<f64> {
        let gain = self.read(register::C_GAIN)?;
        let offset = f64::from(self.read(register::C_OFF)?);
        let current = f64::from(self.read(address)?) - (offset + offset);
        Ok(current / (f64::from(gain) * CURRENT_GAIN) * 1.5625 / (SENSE_RESISTOR * 1000.0))
    }

    fn set_low_byte(&self, address: u8, value: i32) -> Result {
        self.modify(address, 0x00FF, u16::from(value as u8))
    }

    fn set_high_byte(&self, address: u8, value: i32) -> Result {
        self.modify(address, 0xFF00, u16::from(value as u8) << 8)
    }

    #[doc(alias = "SetAlertByChargePercentage")]
    fn alert_by_charge(&self) -> Result {
        self.modify(register::MISC_CFG, 0x0003, 0x0000)
    }

    #[doc(alias = "SetAlertByVoltageFuelGaugePercentage")]
    fn alert_by_voltage(&self) -> Result {
        self.modify(register::MISC_CFG, 0x0003, 0x0003)
    }

    fn set_need_to_restore_parameters(&self, is_needed: bool) -> Result {
        let value = if is_needed { 0x8000 } else { 0 };
        self.modify(register::MISC_CFG, 0x8000, value)
    }

    fn write_model(&self, model: &[u16; 0x30]) -> Result {
        for (address, value) in (register::MODEL_CHR_TBL_START..).zip(model) {
            self.write(address, *value)?;
        }
        Ok(())
    }

    fn has_model(&self, model: &[u16; 0x30]) -> Result<bool> {
        for (address, value) in (register::MODEL_CHR_TBL_START..).zip(model) {
            if self.read(address)? != *value {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Writes the model and hides it again, which happens at most ten times. Returns whether the
    /// chip did hide it.
    fn load_model(&self, model: &[u16; 0x30]) -> Result<bool> {
        loop {
            self.write(register::MODEL_ACCESS_0, 0x0059)?;
            self.write(register::MODEL_ACCESS_1, 0x00C4)?;
            self.write_model(model)?;
            if self.has_model(model)? {
                break;
            }
        }
        for _ in 0..10 {
            self.write(register::MODEL_ACCESS_0, 0x0000)?;
            self.write(register::MODEL_ACCESS_1, 0x0000)?;
            if self.has_model(&[0; 0x30])? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn write_capacities(&self, parameters: &CustomParameters) -> Result {
        self.write_validated(register::FULL_CAP, parameters.fullcap)?;
        self.write(register::DESIGN_CAP, parameters.vffullcap)?;
        self.write_validated(register::FULL_CAP_NOM, parameters.vffullcap)
    }

    /// Loads the parameters if the chip had no power before.
    #[doc(alias = "InitializeSession")]
    fn configure(&self, parameters: &CustomParameters) -> Result {
        if self.read(register::STATUS)? & 0x0002 == 0 {
            return Ok(());
        }
        self.set_need_to_restore_parameters(true)?;
        thread::sleep(TimeSpan::from_millis(500));

        self.write(register::CONFIG, 0x7210)?;
        self.write(register::FILTER_CFG, 0x8784)?;
        self.write(register::RELAX_CFG, parameters.relaxcfg)?;
        self.write(register::LEARN_CFG, 0x2603)?;
        self.write(register::FULL_SOC_THR, parameters.fullsocthr)?;
        self.write(register::I_AVG_EMPTY, parameters.iavgempty)?;
        if !self.load_model(&parameters.modeltbl)? {
            return Ok(());
        }

        self.write_validated(register::R_COMP_0, parameters.rcomp0)?;
        self.write_validated(register::TEMP_CO, parameters.tempco)?;
        self.write(register::I_CHG_TERM, parameters.ichgterm)?;
        self.write(register::T_GAIN, parameters.tgain)?;
        self.write(register::T_OFF, parameters.toff)?;
        self.write_validated(register::V_EMPTY, parameters.vempty)?;
        self.write_validated(register::Q_RESIDUAL_00, parameters.qresidual00)?;
        self.write_validated(register::Q_RESIDUAL_10, parameters.qresidual10)?;
        self.write_validated(register::Q_RESIDUAL_20, parameters.qresidual20)?;
        self.write_validated(register::Q_RESIDUAL_30, parameters.qresidual30)?;
        self.write_capacities(parameters)?;
        thread::sleep(TimeSpan::from_millis(350));

        let charge = self.read(register::SOC_VF)?;
        self.write(register::SOC_VF_ACCESS, 0x0080)?;
        self.write_validated(register::SOC_VF_0, charge)?;
        let qh = self.read(register::QH)?;
        self.write(register::QH_0, qh)?;
        self.write(register::SOC_VF_ACCESS, 0x0000)?;
        self.write_validated(register::CYCLES, NO_CYCLES)?;

        let remaining = charge_of(charge, parameters.vffullcap);
        let reported = remaining.wrapping_mul(parameters.fullcap / parameters.vffullcap);
        self.write_validated(register::REM_CAP_MIX, remaining)?;
        self.write_validated(register::REM_CAP_REP, reported)?;
        self.write_validated(register::D_P_ACC, 0x0C80)?;
        self.write_validated(register::D_Q_ACC, parameters.vffullcap / 0x10)?;
        self.write_capacities(parameters)?;
        self.write(register::SOC_REP, charge)?;

        let status = self.read(register::STATUS)? & !0x0002;
        self.write_validated(register::STATUS, status)?;
        self.write(register::C_GAIN, 0x7FFF)
    }

    fn internal_state(&self) -> Result<InternalState> {
        Ok(InternalState {
            rcomp0: self.read(register::R_COMP_0)?,
            tempco: self.read(register::TEMP_CO)?,
            fullcap: self.read(register::FULL_CAP)?,
            cycles: self.read(register::CYCLES)?,
            fullcapnom: self.read(register::FULL_CAP_NOM)?,
            iavgempty: self.read(register::I_AVG_EMPTY)?,
            qresidual00: self.read(register::Q_RESIDUAL_00)?,
            qresidual10: self.read(register::Q_RESIDUAL_10)?,
            qresidual20: self.read(register::Q_RESIDUAL_20)?,
            qresidual30: self.read(register::Q_RESIDUAL_30)?,
        })
    }

    fn set_internal_state(&self, state: &InternalState) -> Result {
        self.write_validated(register::R_COMP_0, state.rcomp0)?;
        self.write_validated(register::TEMP_CO, state.tempco)?;
        self.write_validated(register::FULL_CAP_NOM, state.fullcapnom)?;
        self.write_validated(register::I_AVG_EMPTY, state.iavgempty)?;
        self.write_validated(register::Q_RESIDUAL_00, state.qresidual00)?;
        self.write_validated(register::Q_RESIDUAL_10, state.qresidual10)?;
        self.write_validated(register::Q_RESIDUAL_20, state.qresidual20)?;
        self.write_validated(register::Q_RESIDUAL_30, state.qresidual30)?;
        thread::sleep(TimeSpan::from_millis(350));

        let full = self.read(register::FULL_CAP_0)?;
        let charge = self.read(register::SOC_MIX)?;
        self.write_validated(register::REM_CAP_MIX, charge_of(charge, full))?;
        self.write_validated(register::FULL_CAP, state.fullcap)?;
        self.write_validated(register::D_P_ACC, 0x0C80)?;
        self.write_validated(register::D_Q_ACC, state.fullcapnom / 0x10)?;
        thread::sleep(TimeSpan::from_millis(350));

        self.write_validated(register::CYCLES, state.cycles)?;
        if state.cycles >= 0x100 {
            self.write_validated(register::LEARN_CFG, 0x2673)?;
        }
        Ok(())
    }
}

/// Returns the part of a capacity for a charge in 256ths of a percent.
///
/// The product only wraps for a charge above one hundred percent.
fn charge_of(charge: u16, capacity: u16) -> u16 {
    let product = i32::from(charge).wrapping_mul(i32::from(capacity));
    (product / (100 << 8)) as u16
}

/// The fuel gauge of the battery.
///
/// Everything that fails is tried again for up to ten seconds, except in [`Self::new`]. Values that
/// the chip does not keep are written again without end.
#[doc(alias = "Max17050Driver")]
pub struct Battery<D>(Mutex<Chip<D>>);

impl<D: Device> Battery<D> {
    /// Configures the chip at [`MAX17050`](crate::device_code::MAX17050).
    ///
    /// The vendor and the version of the battery are in the calibration data. Without that, upstream
    /// takes an empty vendor and version 0.
    pub fn new(device: D, vendor: &[u8], version: u8) -> Result<Self> {
        let chip = Chip(device);
        chip.configure(CustomParameters::for_battery(vendor, version))?;
        chip.write(register::SHDN_TIMER, 0xE000)?;
        Ok(Self(Mutex::new(chip)))
    }

    fn with_chip<T>(&self, action: impl Fn(&Chip<D>) -> Result<T>) -> Result<T> {
        retry(|| action(&self.0.lock()))
    }

    /// Returns the charge that the chip calculated from everything it knows.
    #[doc(alias = "GetBatteryChargePercentage")]
    pub fn charge_percentage(&self) -> Result<f32> {
        let percentage = self.with_chip(|chip| chip.read_fraction(register::SOC_REP))?;
        Ok(percentage as f32)
    }

    /// Returns the charge that the chip calculated from the voltage.
    #[doc(alias = "GetBatteryVoltageFuelGaugePercentage")]
    pub fn voltage_fuel_gauge_percentage(&self) -> Result<f32> {
        let percentage = self.with_chip(|chip| chip.read_fraction(register::SOC_VF))?;
        Ok(percentage as f32)
    }

    /// Returns milliampere hours.
    #[doc(alias = "GetBatteryFullCapacity")]
    pub fn full_capacity(&self) -> Result<i32> {
        let capacity = self.with_chip(|chip| chip.read_capacity(register::FULL_CAP))?;
        Ok(capacity as i32)
    }

    /// Returns milliampere hours.
    #[doc(alias = "GetBatteryRemainingCapacity")]
    pub fn remaining_capacity(&self) -> Result<i32> {
        let capacity = self.with_chip(|chip| chip.read_capacity(register::REM_CAP_REP))?;
        Ok(capacity as i32)
    }

    #[doc(alias = "SetBatteryChargePercentageMinimumAlertThreshold")]
    pub fn set_charge_percentage_minimum_alert(&self, percentage: f32) -> Result {
        self.with_chip(|chip| {
            chip.alert_by_charge()?;
            chip.set_low_byte(register::SOC_ALRT_THRESHOLD, percentage as i32)
        })
    }

    #[doc(alias = "SetBatteryChargePercentageMaximumAlertThreshold")]
    pub fn set_charge_percentage_maximum_alert(&self, percentage: f32) -> Result {
        self.with_chip(|chip| {
            chip.alert_by_charge()?;
            chip.set_high_byte(register::SOC_ALRT_THRESHOLD, percentage as i32)
        })
    }

    #[doc(alias = "SetBatteryVoltageFuelGaugePercentageMinimumAlertThreshold")]
    pub fn set_voltage_fuel_gauge_percentage_minimum_alert(&self, percentage: f32) -> Result {
        self.with_chip(|chip| {
            chip.alert_by_voltage()?;
            chip.set_low_byte(register::SOC_ALRT_THRESHOLD, percentage as i32)
        })
    }

    #[doc(alias = "SetBatteryVoltageFuelGaugePercentageMaximumAlertThreshold")]
    pub fn set_voltage_fuel_gauge_percentage_maximum_alert(&self, percentage: f32) -> Result {
        self.with_chip(|chip| {
            chip.alert_by_voltage()?;
            chip.set_high_byte(register::SOC_ALRT_THRESHOLD, percentage as i32)
        })
    }

    /// Sets from which charge on the battery counts as full.
    #[doc(alias = "SetBatteryFullChargeThreshold")]
    pub fn set_full_charge_threshold(&self, percentage: f32) -> Result {
        let value = (f64::from(percentage) * 256.0) as i32 as u16;
        self.with_chip(|chip| chip.write(register::FULL_SOC_THR, value))
    }

    /// Returns milliamperes. While the battery supplies the console this is a large number instead
    /// of a negative one, like upstream.
    #[doc(alias = "GetBatteryAverageCurrent")]
    pub fn average_current(&self) -> Result<i32> {
        let current = self.with_chip(|chip| chip.read_current(register::AVERAGE_CURRENT))?;
        Ok(current as i32)
    }

    /// Returns the current at this moment like [`Self::average_current`].
    #[doc(alias = "GetBatteryCurrent")]
    pub fn current(&self) -> Result<i32> {
        let current = self.with_chip(|chip| chip.read_current(register::CURRENT))?;
        Ok(current as i32)
    }

    #[doc(alias = "GetBatteryInternalState")]
    pub fn internal_state(&self) -> Result<InternalState> {
        self.with_chip(Chip::internal_state)
    }

    #[doc(alias = "SetBatteryInternalState")]
    pub fn set_internal_state(&self, state: &InternalState) -> Result {
        self.with_chip(|chip| chip.set_internal_state(state))
    }

    /// Returns whether the chip lost its [`InternalState`].
    #[doc(alias = "GetBatteryNeedToRestoreParameters")]
    pub fn needs_to_restore_parameters(&self) -> Result<bool> {
        let value = self.with_chip(|chip| chip.read(register::MISC_CFG))?;
        Ok(value & 0x8000 != 0)
    }

    #[doc(alias = "SetBatteryNeedToRestoreParameters")]
    pub fn set_need_to_restore_parameters(&self, is_needed: bool) -> Result {
        self.with_chip(|chip| chip.set_need_to_restore_parameters(is_needed))
    }

    /// Returns whether the chip turns itself off when the bus is off.
    #[doc(alias = "IsBatteryI2cShutdownEnabled")]
    pub fn is_i2c_shutdown_enabled(&self) -> Result<bool> {
        let value = self.with_chip(|chip| chip.read(register::CONFIG))?;
        Ok(value & 0x0040 != 0)
    }

    #[doc(alias = "SetBatteryI2cShutdownEnabled")]
    pub fn set_i2c_shutdown_enabled(&self, is_enabled: bool) -> Result {
        let value = if is_enabled { 0x0040 } else { 0 };
        self.with_chip(|chip| chip.modify(register::CONFIG, 0x0040, value))
    }

    #[doc(alias = "IsBatteryPresent")]
    pub fn is_present(&self) -> Result<bool> {
        let status = self.with_chip(|chip| chip.read(register::STATUS))?;
        Ok(status & 0x0008 == 0)
    }

    #[doc(alias = "GetBatteryCycles")]
    pub fn cycles(&self) -> Result<u16> {
        let cycles = self.with_chip(|chip| chip.read(register::CYCLES))?;
        Ok(cycles.saturating_sub(NO_CYCLES))
    }

    /// Starts to count from zero. Upstream's function takes a number, but only allows zero.
    #[doc(alias = "SetBatteryCycles")]
    pub fn reset_cycles(&self) -> Result {
        self.with_chip(|chip| chip.write(register::CYCLES, NO_CYCLES))
    }

    /// Returns the part of its first capacity that the battery still has.
    #[doc(alias = "GetBatteryAge")]
    pub fn age(&self) -> Result<f32> {
        let percentage = self.with_chip(|chip| chip.read_fraction(register::AGE))?;
        Ok(percentage as f32)
    }

    /// Returns degrees Celsius. Below zero this is a large number, like upstream.
    #[doc(alias = "GetBatteryTemperature")]
    pub fn temperature(&self) -> Result<f32> {
        let temperature = self.with_chip(|chip| chip.read_fraction(register::TEMPERATURE))?;
        Ok(temperature as f32)
    }

    #[doc(alias = "GetBatteryMaximumTemperature")]
    pub fn maximum_temperature(&self) -> Result<f32> {
        let value = self.with_chip(|chip| chip.read(register::MAX_MIN_TEMP))?;
        Ok(f32::from(value >> 8))
    }

    #[doc(alias = "SetBatteryTemperatureMinimumAlertThreshold")]
    pub fn set_temperature_minimum_alert(&self, degrees: f32) -> Result {
        self.with_chip(|chip| chip.set_low_byte(register::T_ALRT_THRESHOLD, degrees as i32))
    }

    #[doc(alias = "SetBatteryTemperatureMaximumAlertThreshold")]
    pub fn set_temperature_maximum_alert(&self, degrees: f32) -> Result {
        self.with_chip(|chip| chip.set_high_byte(register::T_ALRT_THRESHOLD, degrees as i32))
    }

    /// Returns millivolts.
    #[doc(alias = "GetBatteryVCell")]
    pub fn v_cell(&self) -> Result<i32> {
        self.with_chip(|chip| chip.read_cell_voltage(register::V_CELL))
    }

    /// Returns millivolts.
    #[doc(alias = "GetBatteryAverageVCell")]
    pub fn average_v_cell(&self) -> Result<i32> {
        self.with_chip(|chip| chip.read_cell_voltage(register::AVERAGE_V_CELL))
    }

    /// Returns over which time [`Self::average_v_cell`] is measured.
    #[doc(alias = "GetBatteryAverageVCellTime")]
    pub fn average_v_cell_time(&self) -> Result<TimeSpan> {
        let value = self.with_chip(|chip| chip.read(register::FILTER_CFG))?;
        let milliseconds = 175.8 * f64::from(1_u32 << (6 + (value >> 4 & 7)));
        Ok(TimeSpan::from_micros((milliseconds * 1000.0) as i64))
    }

    /// Returns the millivolts that the battery would have without load.
    #[doc(alias = "GetBatteryOpenCircuitVoltage")]
    pub fn open_circuit_voltage(&self) -> Result<i32> {
        let value = self.with_chip(|chip| chip.read(register::V_FOC_V))?;
        Ok(1250 * i32::from(value >> 4) / 1000)
    }

    /// Takes millivolts and rounds them up to 20.
    #[doc(alias = "SetBatteryVoltageMinimumAlertThreshold")]
    pub fn set_voltage_minimum_alert(&self, millivolts: i32) -> Result {
        let value = millivolts.saturating_add(19) / 20;
        self.with_chip(|chip| chip.set_low_byte(register::V_ALRT_THRESHOLD, value))
    }

    /// Takes millivolts and rounds them down to 20.
    #[doc(alias = "SetBatteryVoltageMaximumAlertThreshold")]
    pub fn set_voltage_maximum_alert(&self, millivolts: i32) -> Result {
        self.with_chip(|chip| chip.set_high_byte(register::V_ALRT_THRESHOLD, millivolts / 20))
    }
}

impl<D> fmt::Debug for Battery<D> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Battery").finish_non_exhaustive()
    }
}
