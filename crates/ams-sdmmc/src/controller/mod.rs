// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The controllers of the Tegra X1.

mod gpio;
mod pads;
mod pinmux;
mod power;
mod regulator;
mod standard;

use core::fmt;

use ams_dd::{DeviceVirtualAddress, PhysicalAddress};
use ams_reg::Registers;
use ams_results::{Result, sdmmc};
use ams_tegra::{State, Switch};
use ams_util::Timer;

use self::power::SdCardPower;
use self::standard::{DEFAULT_CHECK_TRANSFER_INTERVAL_MS, DeviceBuffer};
use crate::clock_reset::ClockReset;
use crate::registers::*;
use crate::timeout::Timeout;
use crate::{
    BusPower, BusWidth, Command, Completion, Environment, HostController, Location, ResponseType,
    Soc, SpeedMode, Transfer, Wakeup,
};

const TUNING_COMMAND_TIMEOUT_MS: u32 = 5;

/// The controllers that the console uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Instance {
    /// The SD card.
    #[doc(alias = "Sdmmc1Controller")]
    Sdmmc1,
    /// The controller of the game card slot.
    #[doc(alias = "Sdmmc2Controller")]
    Sdmmc2,
    /// The eMMC.
    #[doc(alias = "Sdmmc4Controller")]
    Sdmmc4,
}

impl Instance {
    pub const fn physical_address(self) -> PhysicalAddress {
        match self {
            Self::Sdmmc1 => 0x700B_0000,
            Self::Sdmmc2 => 0x700B_0200,
            Self::Sdmmc4 => 0x700B_0600,
        }
    }

    pub const fn interrupt_number(self) -> u32 {
        match self {
            Self::Sdmmc1 => 46,
            Self::Sdmmc2 => 47,
            Self::Sdmmc4 => 63,
        }
    }
}

/// What the controller needs to continue after sleep.
#[derive(Clone, Copy, Debug)]
struct SleepState {
    bus_power: BusPower,
    bus_width: BusWidth,
    speed_mode: SpeedMode,
    tap: u8,
    power_saving: bool,
}

/// One of the SDMMC controllers.
///
/// All controllers share clock registers and pads, so do not initialize two of
/// them at the same time.
#[doc(alias = "SdmmcController")]
#[doc(alias = "SdHostStandardController")]
pub struct Controller<E> {
    environment: E,
    instance: Instance,
    clock_reset: ClockReset,
    buffers: [Option<DeviceBuffer>; 3],
    next_dma_address: u64,
    check_transfer_interval_ms: u32,
    device_clock_khz: u32,
    is_power_saving: bool,
    is_device_clock_enabled: bool,
    is_shutdown: bool,
    /// Set while the controller sleeps.
    sleep_state: Option<SleepState>,
    speed_mode: SpeedMode,
    hs400_tap: Option<u8>,
    drive_strength_status: Result,
    power: SdCardPower,
    power_state: BusPower,
}

impl<E> fmt::Debug for Controller<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Controller")
            .field("instance", &self.instance)
            .field("speed_mode", &self.speed_mode)
            .field("is_shutdown", &self.is_shutdown)
            .field("sleep_state", &self.sleep_state)
            .finish_non_exhaustive()
    }
}

impl<E: Environment> Controller<E> {
    pub const fn new(instance: Instance, environment: E) -> Self {
        Self {
            environment,
            instance,
            clock_reset: ClockReset::new(instance),
            buffers: [None; 3],
            next_dma_address: 0,
            check_transfer_interval_ms: DEFAULT_CHECK_TRANSFER_INTERVAL_MS,
            device_clock_khz: 0,
            is_power_saving: false,
            is_device_clock_enabled: false,
            is_shutdown: true,
            sleep_state: None,
            speed_mode: SpeedMode::MmcIdentification,
            hs400_tap: None,
            drive_strength_status: Err(sdmmc::DRIVE_STRENGTH_CALIBRATION_NOT_COMPLETED),
            power: SdCardPower::new(),
            power_state: BusPower::Off,
        }
    }

    pub const fn environment(&self) -> &E {
        &self.environment
    }

    fn registers(&self) -> E::Registers<Sdmmc> {
        self.environment
            .registers(Location::new(self.instance.physical_address()))
    }

    fn release_reset(&mut self, speed_mode: SpeedMode) {
        if self.clock_reset.is_available(&self.environment) {
            self.stop_device_clock();
            self.read_back();
        }
        let (source_khz, _) = clock_setting(speed_mode);
        self.clock_reset
            .release_reset(&self.environment, source_khz);
    }

    fn startup_core(&mut self, bus_power: BusPower) -> Result {
        self.set_schmitt_trigger(bus_power);

        let soc = self.environment.soc();
        let registers = self.registers();
        registers.modify(IO_SPARE, IO_SPARE_SPARE_OUT_3.value(CommandDelay::OneCycle));
        registers.modify(VENDOR_IO_TRIM_CNTRL, VENDOR_IO_TRIM_CNTRL_SEL_VREG.value(0));
        registers.modify(
            VENDOR_CLOCK_CNTRL,
            VENDOR_CLOCK_CNTRL_TRIM_VAL.value(self.instance.outbound_tap(soc)),
        );
        registers.modify(
            VENDOR_CLOCK_CNTRL,
            VENDOR_CLOCK_CNTRL_SPI_MODE_CLKEN_OVERRIDE.value(ClockEnableOverride::Normal),
        );
        self.read_back();
        self.instance.set_slew_codes(&self.environment);
        registers.modify(
            SDMEMCOMPPADCTRL,
            SDMEMCOMPPADCTRL_SDMMC2TMC_CFG_SDMEMCOMP_VREF_SEL
                .value(self.instance.reference_voltage(soc)),
        );

        self.set_calibration_offsets(bus_power);
        self.calibrate_drive_strength(bus_power);
        self.enable_internal_clock()
    }

    /// Turns on the device. Only the SD card has a power switch.
    fn power_on(&mut self, bus_power: BusPower) {
        if self.instance == Instance::Sdmmc1 {
            assert!(bus_power == BusPower::V3_3);
            self.power.power_on(&self.environment);
            self.power_state = BusPower::V3_3;
        }
    }

    fn power_off(&mut self) {
        if self.instance != Instance::Sdmmc1 || self.power_state == BusPower::Off {
            return;
        }

        if self.power_state == BusPower::V3_3 {
            self.lower_bus_power();
        }
        pinmux::set_sdmmc1_output_high(&self.environment);
        // Nothing useful can be done if this fails.
        let _ = self.power.power_off(&self.environment);
        self.power_state = BusPower::Off;
        pinmux::set_sdmmc1_reset_state(&self.environment);
    }

    /// # Panics
    ///
    /// Panics if the controller is not the one of the SD card.
    fn lower_bus_power(&mut self) {
        assert!(self.instance == Instance::Sdmmc1);
        self.power.lower_bus_power(&self.environment);
        self.power_state = BusPower::V1_8;
    }

    fn set_schmitt_trigger(&self, bus_power: BusPower) {
        if self.instance != Instance::Sdmmc1 {
            return;
        }
        self.read_back();
        let enable = match (self.environment.soc(), bus_power) {
            (Soc::Mariko, _) | (Soc::Erista, BusPower::V1_8) => true,
            (Soc::Erista, BusPower::V3_3) => false,
            (Soc::Erista, BusPower::Off) => panic!("the bus is off"),
        };
        pinmux::set_sdmmc1_schmitt_trigger(&self.environment, enable);
    }

    #[doc(alias = "IsNeedPeriodicDriveStrengthCalibration")]
    fn needs_periodic_calibration(&self) -> bool {
        self.instance == Instance::Sdmmc1 && self.environment.soc() == Soc::Erista
    }

    #[doc(alias = "SetDriveCodeOffsets")]
    fn set_calibration_offsets(&self, bus_power: BusPower) {
        let (down, up) = self
            .instance
            .calibration_offsets(self.environment.soc(), bus_power);
        self.registers().modify(
            AUTO_CAL_CONFIG,
            AUTO_CAL_CONFIG_AUTO_CAL_PD_OFFSET.value(down)
                | AUTO_CAL_CONFIG_AUTO_CAL_PU_OFFSET.value(up),
        );
        // A calibration right after this fails without the wait.
        self.environment.wait_us(1000);
    }

    fn calibrate_drive_strength(&mut self, bus_power: BusPower) {
        let registers = self.registers();
        let was_running = self.is_bus_clock_running();
        if was_running {
            self.set_bus_clock(false);
        }

        if registers.get(SDMEMCOMPPADCTRL, SDMEMCOMPPADCTRL_PAD_E_INPUT_OR_E_PWRD) == 0 {
            registers.modify(
                SDMEMCOMPPADCTRL,
                SDMEMCOMPPADCTRL_PAD_E_INPUT_OR_E_PWRD.value(1),
            );
            self.read_back();
            self.environment.wait_us(1);
        }

        registers.modify(
            AUTO_CAL_CONFIG,
            AUTO_CAL_CONFIG_AUTO_CAL_START.value(State::Enabled)
                | AUTO_CAL_CONFIG_AUTO_CAL_ENABLE.value(State::Enabled),
        );
        self.read_back();
        self.environment.wait_us(2);

        self.drive_strength_status = self.wait_for_calibration();
        if self.drive_strength_status == Err(sdmmc::DRIVE_STRENGTH_CALIBRATION_SOFTWARE_TIMEOUT) {
            self.read_back();
            self.instance
                .set_default_drive_strength(&self.environment, bus_power);
            registers.modify(
                AUTO_CAL_CONFIG,
                AUTO_CAL_CONFIG_AUTO_CAL_ENABLE.value(State::Disabled),
            );
        }

        registers.modify(
            SDMEMCOMPPADCTRL,
            SDMEMCOMPPADCTRL_PAD_E_INPUT_OR_E_PWRD.value(0),
        );
        if was_running {
            self.set_bus_clock(true);
        }
    }

    fn wait_for_calibration(&self) -> Result {
        let registers = self.registers();
        let mut timeout = Timeout::new(&self.environment, 10);
        while registers.get(AUTO_CAL_STATUS, AUTO_CAL_STATUS_AUTO_CAL_ACTIVE) == Activity::Active {
            if !timeout.update(&self.environment) {
                return Err(sdmmc::DRIVE_STRENGTH_CALIBRATION_SOFTWARE_TIMEOUT);
            }
        }
        match registers.get(AUTO_CAL_STATUS, AUTO_CAL_STATUS_AUTO_CAL_PULLUP) & 0x1F {
            0x1F => Err(sdmmc::SDMMC_COMP_SHORT_TO_GND),
            0 => Err(sdmmc::SDMMC_COMP_OPEN),
            _ => Ok(()),
        }
    }

    /// Calibrates before a command if the clock stopped after the last one.
    fn calibrate_for_command(&mut self) {
        if self.needs_periodic_calibration() && self.is_power_saving {
            self.calibrate_drive_strength(self.read_bus_power());
        }
    }

    #[doc(alias = "SetClockTrimmer")]
    fn set_tap(&self, speed_mode: SpeedMode, tap: u8) -> Result {
        let registers = self.registers();
        if speed_mode == SpeedMode::MmcHs400 {
            registers.modify(
                VENDOR_CAP_OVERRIDES,
                VENDOR_CAP_OVERRIDES_DQS_TRIM_VAL.value(40),
            );
        }
        registers.modify(
            VENDOR_TUNING_CNTRL0,
            VENDOR_TUNING_CNTRL0_TAP_VALUE_UPDATED_BY_HW.value(TapUpdate::NotUpdatedByHw),
        );
        registers.modify(
            VENDOR_CLOCK_CNTRL,
            VENDOR_CLOCK_CNTRL_TAP_VAL.value(tap.into()),
        );
        self.reset_command_and_data_lines()
    }

    #[doc(alias = "GetCurrentTapValue")]
    fn current_tap(&self) -> u8 {
        self.registers()
            .get(VENDOR_CLOCK_CNTRL, VENDOR_CLOCK_CNTRL_TAP_VAL) as u8
    }

    fn calibrate_dll(&self) -> Result {
        let was_running = self.is_bus_clock_running();
        if !was_running {
            self.set_bus_clock(true);
        }
        let result = self.run_dll_calibration();
        if !was_running {
            self.set_bus_clock(false);
        }
        result
    }

    fn run_dll_calibration(&self) -> Result {
        let registers = self.registers();
        registers.modify(
            VENDOR_DLLCAL_CFG,
            VENDOR_DLLCAL_CFG_CALIBRATE.value(Switch::Enable),
        );

        let mut timeout = Timeout::new(&self.environment, 5);
        while registers.get(VENDOR_DLLCAL_CFG, VENDOR_DLLCAL_CFG_CALIBRATE) == Switch::Enable {
            if !timeout.update(&self.environment) {
                return Err(sdmmc::SDMMC_DLL_CALIBRATION_SOFTWARE_TIMEOUT);
            }
        }

        let mut timeout = Timeout::new(&self.environment, 10);
        while registers.get(VENDOR_DLLCAL_CFG_STA, VENDOR_DLLCAL_CFG_STA_DLL_CAL_ACTIVE)
            == Calibration::Running
        {
            if !timeout.update(&self.environment) {
                return Err(sdmmc::SDMMC_DLL_APPLICATION_SOFTWARE_TIMEOUT);
            }
        }
        Ok(())
    }

    fn set_speed_mode_with_tap(&mut self, speed_mode: SpeedMode, tap: u8) -> Result {
        let was_running = self.is_bus_clock_running();
        if was_running {
            self.set_bus_clock(false);
        }

        // The vendor does not start the clock again if this fails.
        self.set_tap(speed_mode, tap)?;
        self.select_timing(speed_mode);

        let (source_khz, divisor) = clock_setting(speed_mode);
        let actual_khz = self
            .clock_reset
            .set_frequency_khz(&self.environment, source_khz);
        self.device_clock_khz = actual_khz.div_ceil(divisor);
        debug_assert!(divisor == 1 || divisor.is_multiple_of(2));
        let half = divisor / 2;
        self.registers().modify(
            CLOCK_CONTROL,
            CLOCK_CONTROL_SDCLK_FREQUENCY_SELECT.value(half & 0xFF)
                | CLOCK_CONTROL_UPPER_BITS_OF_SDCLK_FREQUENCY_SELECT.value(half >> 8),
        );

        if was_running {
            self.set_bus_clock(true);
        }
        if speed_mode == SpeedMode::MmcHs400 {
            self.calibrate_dll()?;
        }
        self.speed_mode = speed_mode;
        Ok(())
    }

    fn select_timing(&self, speed_mode: SpeedMode) {
        let registers = self.registers();
        let set_uhs_mode = |mode| {
            registers.modify(HOST_CONTROL2, HOST_CONTROL2_UHS_MODE_SELECT.value(mode));
            Signaling::V1_8
        };
        let set_high_speed = |value| {
            registers.modify(HOST_CONTROL, HOST_CONTROL_HIGH_SPEED_ENABLE.value(value));
            Signaling::V3_3
        };

        let signaling = match speed_mode {
            SpeedMode::MmcIdentification
            | SpeedMode::SdCardIdentification
            | SpeedMode::MmcLegacySpeed
            | SpeedMode::SdCardDefaultSpeed => set_high_speed(HighSpeed::NormalSpeed),
            SpeedMode::MmcHighSpeed | SpeedMode::SdCardHighSpeed => {
                set_high_speed(HighSpeed::HighSpeed)
            }
            SpeedMode::MmcHs200 | SpeedMode::GcAsicFpgaSpeed | SpeedMode::GcAsicSpeed => {
                set_uhs_mode(UhsMode::HS200)
            }
            SpeedMode::MmcHs400 => set_uhs_mode(UhsMode::Hs400),
            SpeedMode::SdCardSdr12 => set_uhs_mode(UhsMode::Sdr12),
            SpeedMode::SdCardSdr50 | SpeedMode::SdCardSdr104 => set_uhs_mode(UhsMode::Sdr104),
            SpeedMode::SdCardSdr25 | SpeedMode::SdCardDdr50 => unsupported(speed_mode),
        };
        registers.modify(
            HOST_CONTROL2,
            HOST_CONTROL2_1_8V_SIGNALING_ENABLE.value(signaling),
        );
        self.read_back();
    }

    fn issue_tuning_command(&self, command_index: u8) -> Result {
        assert!(!self.is_power_saving);
        self.wait_until_ready(true)?;
        self.set_transfer_for_tuning();

        let registers = self.registers();
        let interrupt = self.environment.interrupt();
        let ready = |value| NORMAL_INTERRUPT_BUFFER_READ_READY.value(value);
        if interrupt.is_some() {
            self.clear_interrupt();
            registers.modify(NORMAL_SIGNAL_ENABLE, ready(Interrupt::Enabled));
        }
        registers.modify(NORMAL_INT_ENABLE, ready(Interrupt::Enabled));
        registers.write(NORMAL_INT_STATUS, registers.read(NORMAL_INT_STATUS));

        // The clock must not run while the command starts.
        self.set_bus_clock(false);
        self.set_command(&Command::new(command_index, 0, ResponseType::R1), true);
        self.read_back();
        self.environment.wait_us(1);
        let _ = self.reset_command_and_data_lines();
        self.set_bus_clock(true);

        let result = self.wait_for_tuning_block();

        if interrupt.is_some() {
            registers.modify(NORMAL_SIGNAL_ENABLE, ready(Interrupt::Masked));
        }
        registers.modify(NORMAL_INT_ENABLE, ready(Interrupt::Masked));
        self.read_back();
        self.wait_clocks(8);
        result
    }

    fn wait_for_tuning_block(&self) -> Result {
        let registers = self.registers();
        let ready = NORMAL_INTERRUPT_BUFFER_READ_READY.value(Interrupt::Enabled);

        self.read_back();
        if let Some(interrupt) = self.environment.interrupt() {
            return match interrupt.wait(TUNING_COMMAND_TIMEOUT_MS) {
                Wakeup::Interrupt => {
                    registers.write_fields(NORMAL_INT_STATUS, ready);
                    self.clear_interrupt();
                    Ok(())
                }
                Wakeup::Removed => Err(sdmmc::DEVICE_REMOVED),
                Wakeup::Timeout => Err(self.abort(sdmmc::ISSUE_TUNING_COMMAND_SOFTWARE_TIMEOUT)),
            };
        }

        let mut timeout = Timeout::new(&self.environment, TUNING_COMMAND_TIMEOUT_MS);
        while !registers.has(NORMAL_INT_STATUS, ready) {
            if !timeout.update(&self.environment) {
                return Err(self.abort(sdmmc::ISSUE_TUNING_COMMAND_SOFTWARE_TIMEOUT));
            }
        }
        registers.write_fields(NORMAL_INT_STATUS, ready);
        Ok(())
    }
}

impl<E: Environment> Timer for Controller<E> {
    fn now_us(&self) -> u32 {
        self.environment.now_us()
    }

    fn wait_us(&self, us: u32) {
        self.environment.wait_us(us);
    }
}

impl<E: Environment> HostController for Controller<E> {
    const ENABLE_MMC_HS400: bool = E::ENABLE_MMC_HS400;
    const ENABLE_SD_UHS_I: bool = E::ENABLE_SD_UHS_I;

    fn initialize(&mut self) {
        if self.instance == Instance::Sdmmc1 {
            self.power.initialize(&self.environment);
        }
        self.instance.initialize_pads(&self.environment);
        self.clock_reset.initialize(&self.environment);
    }

    fn finalize(&mut self) {}

    fn register_device_virtual_address(
        &mut self,
        buffer: usize,
        size: usize,
        address: DeviceVirtualAddress,
    ) {
        let slot = self.buffers.iter_mut().find(|slot| slot.is_none());
        *slot.expect("too many registered buffers") = Some(DeviceBuffer {
            address: buffer,
            size,
            device_address: address,
        });
    }

    fn unregister_device_virtual_address(
        &mut self,
        buffer: usize,
        size: usize,
        address: DeviceVirtualAddress,
    ) {
        let registered = Some(DeviceBuffer {
            address: buffer,
            size,
            device_address: address,
        });
        let slot = self.buffers.iter_mut().find(|slot| **slot == registered);
        *slot.expect("the buffer is not registered") = None;
    }

    fn startup(
        &mut self,
        bus_power: BusPower,
        bus_width: BusWidth,
        speed_mode: SpeedMode,
        power_saving: bool,
    ) -> Result {
        assert!(self.sleep_state.is_none(), "the controller sleeps");

        self.release_reset(speed_mode);
        self.is_shutdown = false;
        self.power_on(bus_power);
        self.startup_core(bus_power)?;

        self.write_bus_width(bus_width);
        self.set_bus_power(bus_power);
        self.set_speed_mode(speed_mode)?;
        self.set_power_saving(power_saving);
        self.start_device_clock();
        self.read_back();
        Ok(())
    }

    fn shutdown(&mut self) {
        if self.is_shutdown {
            return;
        }

        let is_awake = self.sleep_state.is_none();
        if is_awake {
            self.stop_device_clock();
            self.set_bus_power(BusPower::Off);
            self.read_back();
        }
        self.power_off();
        if is_awake {
            self.clock_reset.assert_reset(&self.environment);
        }
        self.is_shutdown = true;
    }

    fn put_to_sleep(&mut self) {
        if self.is_shutdown || self.sleep_state.is_some() {
            return;
        }

        self.sleep_state = Some(SleepState {
            bus_power: self.read_bus_power(),
            bus_width: self.read_bus_width(),
            speed_mode: self.speed_mode,
            tap: self.current_tap(),
            power_saving: self.is_power_saving,
        });
        self.stop_device_clock();
        self.set_bus_power(BusPower::Off);
        self.read_back();
        self.clock_reset.assert_reset(&self.environment);
    }

    fn awaken(&mut self) -> Result {
        if self.is_shutdown {
            return Ok(());
        }
        let Some(state) = self.sleep_state.take() else {
            return Ok(());
        };

        self.instance.clear_pad_parked(&self.environment);
        self.release_reset(state.speed_mode);
        self.startup_core(state.bus_power)?;
        self.write_bus_width(state.bus_width);
        self.set_bus_power(state.bus_power);
        self.set_speed_mode_with_tap(state.speed_mode, state.tap)?;
        self.set_power_saving(state.power_saving);
        self.start_device_clock();
        self.read_back();
        Ok(())
    }

    fn switch_to_sdr12(&mut self) -> Result {
        let has_data_lines = |this: &Self, level| {
            this.registers().has(
                PRESENT_STATE,
                PRESENT_STATE_DAT0_3_LINE_SIGNAL_LEVEL.value(level),
            )
        };

        self.set_bus_clock(false);
        // The card holds the lines low while it waits for the lower voltage.
        if !has_data_lines(self, 0b0000) {
            return Err(sdmmc::SD_CARD_NOT_READY_TO_VOLTAGE_SWITCH);
        }

        self.set_speed_mode(SpeedMode::SdCardSdr12)?;
        self.read_back();
        self.lower_bus_power();
        self.set_schmitt_trigger(BusPower::V1_8);
        self.set_calibration_offsets(BusPower::V1_8);
        self.calibrate_drive_strength(BusPower::V1_8);
        self.set_bus_power(BusPower::V1_8);
        self.read_back();
        self.environment.wait_us(5000);

        if self
            .registers()
            .get(HOST_CONTROL2, HOST_CONTROL2_1_8V_SIGNALING_ENABLE)
            != Signaling::V1_8
        {
            return Err(sdmmc::SD_HOST_STANDARD_FAIL_SWITCH_TO_1_8V);
        }

        self.set_bus_clock(true);
        self.read_back();
        self.environment.wait_us(1000);
        if !has_data_lines(self, 0b1111) {
            return Err(sdmmc::SD_CARD_NOT_COMPLETE_VOLTAGE_SWITCH);
        }
        Ok(())
    }

    fn supports_bus_power(&self, bus_power: BusPower) -> bool {
        bus_power != BusPower::V3_3 || self.instance == Instance::Sdmmc1
    }

    fn bus_power(&self) -> BusPower {
        self.read_bus_power()
    }

    fn supports_bus_width(&self, bus_width: BusWidth) -> bool {
        bus_width != BusWidth::Bits8 || self.instance != Instance::Sdmmc1
    }

    fn set_bus_width(&mut self, bus_width: BusWidth) {
        self.write_bus_width(bus_width);
    }

    fn bus_width(&self) -> BusWidth {
        self.read_bus_width()
    }

    /// # Panics
    ///
    /// Panics if the mode is not supported or if it is
    /// [`SpeedMode::MmcHs400`] without an earlier
    /// [`Self::save_tuning_status_for_hs400`].
    fn set_speed_mode(&mut self, speed_mode: SpeedMode) -> Result {
        let tap = if speed_mode == SpeedMode::MmcHs400 {
            self.hs400_tap.expect("HS400 needs a saved tuning")
        } else {
            self.instance.default_inbound_tap(self.environment.soc())
        };
        self.set_speed_mode_with_tap(speed_mode, tap)
    }

    fn speed_mode(&self) -> SpeedMode {
        self.speed_mode
    }

    fn device_clock_khz(&self) -> u32 {
        self.device_clock_khz
    }

    fn set_power_saving(&mut self, enable: bool) {
        if self.needs_periodic_calibration() && !enable && self.is_device_clock_enabled {
            self.calibrate_drive_strength(self.read_bus_power());
        }
        self.apply_power_saving(enable);
    }

    fn is_power_saving(&self) -> bool {
        self.is_power_saving
    }

    fn enable_device_clock(&mut self) {
        if self.needs_periodic_calibration() && !self.is_power_saving {
            self.calibrate_drive_strength(self.read_bus_power());
        }
        self.start_device_clock();
    }

    fn disable_device_clock(&mut self) {
        self.stop_device_clock();
    }

    fn is_device_clock_enabled(&self) -> bool {
        self.is_device_clock_enabled
    }

    fn max_transfer_blocks(&self) -> u32 {
        MAX_BLOCK_COUNT.into()
    }

    fn set_check_transfer_interval(&mut self, ms: u32) {
        self.check_transfer_interval_ms = ms;
    }

    fn reset_check_transfer_interval(&mut self) {
        self.check_transfer_interval_ms = DEFAULT_CHECK_TRANSFER_INTERVAL_MS;
    }

    /// # Panics
    ///
    /// Panics if the clock of the device is disabled or if a buffer is not
    /// aligned to [`BUFFER_ALIGNMENT`](crate::BUFFER_ALIGNMENT).
    fn issue_command(
        &mut self,
        command: &Command,
        transfer: Option<Transfer<'_>>,
    ) -> Result<Completion> {
        self.calibrate_for_command();
        self.issue(command, transfer)
    }

    fn issue_stop_transmission_command(&mut self) -> Result<u32> {
        self.calibrate_for_command();
        self.issue_stop()
    }

    fn supports_tuning(&self) -> bool {
        true
    }

    fn tune(&mut self, speed_mode: SpeedMode, command_index: u8) -> Result {
        let (tries, iterations) = match speed_mode {
            SpeedMode::MmcHs200 | SpeedMode::MmcHs400 | SpeedMode::SdCardSdr104 => {
                (128, TuningIterations::Tries128)
            }
            SpeedMode::SdCardSdr50 | SpeedMode::GcAsicFpgaSpeed | SpeedMode::GcAsicSpeed => {
                (256, TuningIterations::Tries256)
            }
            _ => unsupported(speed_mode),
        };

        let registers = self.registers();
        registers.write(VENDOR_TUNING_CNTRL1, 0);
        registers.modify(
            VENDOR_TUNING_CNTRL0,
            VENDOR_TUNING_CNTRL0_NUM_TUNING_ITERATIONS.value(iterations),
        );
        registers.modify(VENDOR_TUNING_CNTRL0, VENDOR_TUNING_CNTRL0_MUL_M.value(1));
        registers.modify(
            VENDOR_TUNING_CNTRL0,
            VENDOR_TUNING_CNTRL0_TAP_VALUE_UPDATED_BY_HW.value(TapUpdate::UpdatedByHw),
        );
        registers.modify(
            HOST_CONTROL2,
            HOST_CONTROL2_EXECUTE_TUNING.value(Tuning::Execute),
        );

        for _ in 0..=tries {
            self.check_removed()?;
            // Blocks with errors are normal here. Only the end result counts.
            let _ = self.issue_tuning_command(command_index);
            if registers.get(HOST_CONTROL2, HOST_CONTROL2_EXECUTE_TUNING) == Tuning::Completed {
                break;
            }
        }

        if registers.get(HOST_CONTROL2, HOST_CONTROL2_SAMPLING_CLOCK) != SamplingClock::TunedClock {
            return Err(sdmmc::TUNING_FAILED);
        }
        Ok(())
    }

    fn save_tuning_status_for_hs400(&mut self) {
        self.hs400_tap = Some(self.current_tap());
    }

    fn internal_status(&self) -> Result {
        self.drive_strength_status
    }

    fn is_removed(&self) -> bool {
        self.environment
            .removed_event()
            .is_some_and(|event| event.is_signaled())
    }

    fn clear_removed(&mut self) {
        if let Some(event) = self.environment.removed_event() {
            event.clear();
        }
    }
}

/// Returns the frequency of the clock source and its divisor.
///
/// # Panics
///
/// Panics if the driver does not support the mode.
#[doc(alias = "GetDividerSetting")]
fn clock_setting(speed_mode: SpeedMode) -> (u32, u32) {
    match speed_mode {
        SpeedMode::MmcIdentification => (26_000, 66),
        SpeedMode::MmcLegacySpeed => (26_000, 1),
        SpeedMode::MmcHighSpeed => (52_000, 1),
        SpeedMode::MmcHs200 | SpeedMode::MmcHs400 | SpeedMode::SdCardSdr104 => (200_000, 1),
        SpeedMode::SdCardIdentification => (25_000, 64),
        SpeedMode::SdCardDefaultSpeed | SpeedMode::SdCardSdr12 => (25_000, 1),
        SpeedMode::SdCardHighSpeed => (50_000, 1),
        SpeedMode::SdCardSdr50 => (100_000, 1),
        SpeedMode::GcAsicFpgaSpeed => (40_800, 1),
        SpeedMode::GcAsicSpeed => (200_000, 2),
        SpeedMode::SdCardSdr25 | SpeedMode::SdCardDdr50 => unsupported(speed_mode),
    }
}

fn unsupported(speed_mode: SpeedMode) -> ! {
    panic!("{speed_mode:?} is not supported")
}
