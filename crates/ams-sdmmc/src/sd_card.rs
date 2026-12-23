// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! SD cards.

use core::fmt;

use ams_results::{Result, sdmmc};

use crate::device::Kind;
use crate::timeout::Timeout;
use crate::{
    AccessMode, Buffer, BusPower, BusWidth, Command, Device, DeviceState, DeviceStatus,
    HostController, ResponseType, SD_CARD_SD_STATUS_SIZE, Scr, SdStatus, SpeedMode,
    SwitchFunctionStatus, application_index, index,
};

pub const SD_CARD_WORK_BUFFER_SIZE: usize = SD_CARD_SD_STATUS_SIZE;

const OCR_CARD_POWER_UP_STATUS: u32 = 1 << 31;
const OCR_CARD_CAPACITY_STATUS: u32 = 1 << 30;
const OCR_SWITCHING_TO_1_8_V_ACCEPTED: u32 = 1 << 24;

/// Asks a card for the functions that it supports, without a change.
const CHECK_SUPPORTED_FUNCTIONS: u32 = 0x00FF_FFFF;

/// Cards that need this much current in milliamperes stay in the slower mode.
const CURRENT_LIMIT: u16 = 800;

/// Questions for [`SdCard::switch_function_status`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "SdCardSwitchFunction")]
pub enum SwitchFunction {
    CheckSupportedFunction = 0,
    CheckDefault = 1,
    CheckHighSpeed = 2,
    CheckSdr50 = 3,
    CheckSdr104 = 4,
    CheckDdr50 = 5,
}

/// Knows whether a card is in the slot.
///
/// When the card gets removed, the implementation first signals the
/// [`RemovedEvent`](crate::RemovedEvent) of the controller, so that a running
/// transfer ends. Then it calls [`SdCard::handle_removal`].
pub trait CardDetector {
    fn initialize(&self);
    fn finalize(&self);
    fn is_inserted(&self) -> bool;
    fn put_to_sleep(&self);
    /// Continues after [`Self::put_to_sleep`]. With `force_detection` the card
    /// counts as replaced.
    fn awaken(&self, force_detection: bool);
    /// Returns the time that the state must be stable before it counts.
    #[doc(alias = "GetDebounceMilliSeconds")]
    fn debounce_ms(&self) -> u32;
}

/// The SD card.
#[doc(alias = "SdCardDeviceAccessor")]
pub type SdCard<'a, H> = Device<'a, H, SdCardKind<'a>>;

/// The state of an [`SdCard`].
#[doc(alias = "SdCardDevice")]
pub struct SdCardKind<'a> {
    detector: Option<&'a dyn CardDetector>,
    max_bus_width: BusWidth,
    max_speed_mode: SpeedMode,
    rca: Option<u16>,
    is_uhs_i: bool,
}

impl fmt::Debug for SdCardKind<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SdCardKind")
            .field("max_bus_width", &self.max_bus_width)
            .field("max_speed_mode", &self.max_speed_mode)
            .field("rca", &self.rca)
            .field("is_uhs_i", &self.is_uhs_i)
            .finish_non_exhaustive()
    }
}

impl Kind for SdCardKind<'_> {
    /// The card chooses its address during the activation.
    fn rca(&self) -> u16 {
        self.rca.expect("the card has an address")
    }

    fn reset(&mut self) {
        self.rca = None;
        self.is_uhs_i = false;
    }

    fn initialize(&mut self) {
        if let Some(detector) = self.detector {
            detector.initialize();
        }
    }

    fn finalize(&mut self) {
        if let Some(detector) = self.detector {
            detector.finalize();
        }
    }

    fn prepare_activation<H: HostController>(device: &mut Device<'_, H, Self>) -> Result {
        if let Some(detector) = device.kind.detector {
            device.host.clear_removed();
            if !detector.is_inserted() {
                return Err(sdmmc::NO_DEVICE);
            }
        }
        Ok(())
    }

    fn activate<H: HostController>(device: &mut Device<'_, H, Self>) -> Result {
        let fast = [
            (BusWidth::Bits4, SpeedMode::SdCardSdr104),
            (BusWidth::Bits4, SpeedMode::SdCardSdr104),
            (BusWidth::Bits4, SpeedMode::SdCardHighSpeed),
            (BusWidth::Bits4, SpeedMode::SdCardDefaultSpeed),
            (BusWidth::Bits1, SpeedMode::SdCardHighSpeed),
        ];
        let slow = [
            (BusWidth::Bits4, SpeedMode::SdCardHighSpeed),
            (BusWidth::Bits4, SpeedMode::SdCardHighSpeed),
            (BusWidth::Bits4, SpeedMode::SdCardDefaultSpeed),
            (BusWidth::Bits1, SpeedMode::SdCardHighSpeed),
        ];
        let settings: &[_] = if H::ENABLE_SD_UHS_I { &fast } else { &slow };

        let mut result = Ok(());
        for (i, &(bus_width, speed_mode)) in settings.iter().enumerate() {
            device.kind.max_bus_width = bus_width;
            device.kind.max_speed_mode = speed_mode;

            result = device.start();
            if result.is_ok() {
                if i != 0 {
                    device.log_startup(bus_width, speed_mode, result);
                    device.log_time();
                    device.errors.activation_error_corrections += 1;
                }
                return Ok(());
            }
            device.host.check_removed()?;
            device.log_startup(bus_width, speed_mode, result);
            device.host.shutdown();
        }

        if result == Err(sdmmc::UNEXPECTED_DEVICE_CSD_VALUE)
            && let Some(csd) = device.info.csd
        {
            // One hex number without the version field of the register.
            let value = u128::from_le_bytes(csd.0) & !(0xFF << 120);
            device.log(format_args!("{value:030X}"));
        }
        device.log_time();
        device.check_for_late_removal(result)
    }

    fn transfer<H: HostController>(
        device: &mut Device<'_, H, Self>,
        sector: u32,
        buffer: Buffer<'_>,
    ) -> Result {
        let result = device.transfer_all(sector, buffer, None);
        device.check_for_late_removal(result)
    }

    fn restart<H: HostController>(device: &mut Device<'_, H, Self>) -> Result {
        device.host.shutdown();
        let result = device.start();
        if result.is_err() {
            device.host.check_removed()?;
            device.log_startup(
                device.kind.max_bus_width,
                device.kind.max_speed_mode,
                result,
            );
        }
        result
    }

    fn speed_mode<H: HostController>(device: &mut Device<'_, H, Self>) -> Result<SpeedMode> {
        if device.scr()?.is_before_version_1_1() {
            return Ok(SpeedMode::SdCardDefaultSpeed);
        }
        let is_uhs_i = device.kind.is_uhs_i;
        device.check_supported_functions()?.speed_mode(is_uhs_i)
    }
}

impl<'a, H: HostController> SdCard<'a, H> {
    /// Creates a device that is turned off.
    ///
    /// `work_buffer` needs at least [`SD_CARD_WORK_BUFFER_SIZE`] bytes and the
    /// same alignment as other buffers. No other data should share its cache
    /// lines.
    ///
    /// # Panics
    ///
    /// Panics if `work_buffer` is too small.
    #[doc(alias = "SetSdCardWorkBuffer")]
    pub const fn new(
        host: H,
        work_buffer: &'a mut [u8],
        detector: Option<&'a dyn CardDetector>,
    ) -> Self {
        assert!(work_buffer.len() >= SD_CARD_WORK_BUFFER_SIZE);
        let kind = SdCardKind {
            detector,
            max_bus_width: BusWidth::Bits4,
            max_speed_mode: SpeedMode::SdCardSdr104,
            rca: None,
            is_uhs_i: false,
        };
        Self::from_parts(host, kind, work_buffer)
    }
}

impl<H: HostController> Device<'_, H, SdCardKind<'_>> {
    /// Turns off the controller after the card was removed.
    ///
    /// The card stays inaccessible until it is deactivated and activated again.
    #[doc(alias = "RemovedCallback")]
    pub fn handle_removal(&mut self) {
        self.host.shutdown();
    }

    /// Returns whether a card is in the slot.
    ///
    /// # Panics
    ///
    /// Panics if there is no detector.
    #[doc(alias = "IsSdCardInserted")]
    pub fn is_inserted(&self) -> bool {
        self.kind
            .detector
            .expect("the slot has no detector")
            .is_inserted()
    }

    /// Returns whether the card was removed since the activation.
    #[doc(alias = "IsSdCardRemoved")]
    pub fn is_removed(&self) -> bool {
        self.host.is_removed()
    }

    #[doc(alias = "PutSdCardToSleep")]
    pub fn put_to_sleep(&mut self) {
        if !self.is_awake() {
            return;
        }
        self.set_awake(false);
        if let Some(detector) = self.kind.detector {
            detector.put_to_sleep();
        }
        if self.is_host_in_use() {
            self.host.put_to_sleep();
        }
    }

    /// Continues after [`Self::put_to_sleep`]. If the card does not answer, the
    /// detector handles it as removed.
    #[doc(alias = "AwakenSdCard")]
    pub fn awaken(&mut self) {
        if self.is_awake() {
            return;
        }

        let mut force_detection = false;
        if self.is_host_in_use() {
            force_detection = match self.host.awaken() {
                Ok(()) => self.check_transfer_state().is_err(),
                Err(error) => {
                    self.log(format_args!("A:{:X}", error.raw()));
                    self.log_time();
                    true
                }
            };
        }
        if let Some(detector) = self.kind.detector {
            detector.awaken(force_detection);
        }
        self.set_awake(true);
    }

    #[doc(alias = "GetSdCardScr")]
    pub fn scr(&mut self) -> Result<Scr> {
        self.check_accessible()?;
        self.send_scr()
    }

    #[doc(alias = "GetSdCardSwitchFunctionStatus")]
    pub fn switch_function_status(
        &mut self,
        function: SwitchFunction,
    ) -> Result<SwitchFunctionStatus<'_>> {
        self.check_switch_support()?;
        let mode = match function {
            SwitchFunction::CheckSupportedFunction => return self.check_supported_functions(),
            SwitchFunction::CheckDefault => AccessMode::Default,
            SwitchFunction::CheckHighSpeed => AccessMode::HighSpeed,
            SwitchFunction::CheckSdr50 => AccessMode::Sdr50,
            SwitchFunction::CheckSdr104 => AccessMode::Sdr104,
            SwitchFunction::CheckDdr50 => AccessMode::Ddr50,
        };
        self.send_switch(mode, false)
    }

    /// Returns the current in milliamperes that the card needs in a mode.
    ///
    /// # Panics
    ///
    /// Panics if the mode is not one for SD cards.
    #[doc(alias = "GetSdCardCurrentConsumption")]
    pub fn current_consumption(&mut self, speed_mode: SpeedMode) -> Result<u16> {
        self.check_switch_support()?;
        let mode = match speed_mode {
            SpeedMode::SdCardSdr12 | SpeedMode::SdCardDefaultSpeed => AccessMode::Default,
            SpeedMode::SdCardSdr25 | SpeedMode::SdCardHighSpeed => AccessMode::HighSpeed,
            SpeedMode::SdCardSdr50 => AccessMode::Sdr50,
            SpeedMode::SdCardSdr104 => AccessMode::Sdr104,
            SpeedMode::SdCardDdr50 => AccessMode::Ddr50,
            _ => panic!("{speed_mode:?} is not for SD cards"),
        };
        let status = self.send_switch(mode, false)?;
        if !status.supports(mode) {
            return Err(sdmmc::SD_CARD_NOT_SUPPORT_ACCESS_MODE);
        }
        Ok(status.max_current())
    }

    #[doc(alias = "GetSdCardSdStatus")]
    pub fn sd_status(&mut self) -> Result<SdStatus<'_>> {
        self.check_accessible()?;
        self.send_sd_status()
    }

    /// Returns the number of sectors that are reserved for copy protection.
    #[doc(alias = "GetSdCardProtectedAreaCapacity")]
    pub fn protected_area_capacity(&mut self) -> Result<u32> {
        let csd = self.csd()?;
        self.sd_status()?.protected_area_capacity(&csd)
    }

    /// Finds out whether a communication failure means that the card is gone.
    /// The detector notices that only after some time.
    fn check_for_late_removal(&self, result: Result) -> Result {
        if let Err(error) = result
            && let Some(detector) = self.kind.detector
            && sdmmc::COMMUNICATION_NOT_ATTAINED.contains(error)
        {
            self.host.wait_us(detector.debounce_ms() * 1000);
            self.host.check_removed()?;
        }
        result
    }

    /// Checks that the card knows the switch command.
    fn check_switch_support(&mut self) -> Result {
        if self.scr()?.is_before_version_1_1() {
            return Err(sdmmc::SD_CARD_NOT_SUPPORT_SWITCH_FUNCTION_STATUS);
        }
        Ok(())
    }

    fn send_transfer_app_cmd(&mut self) -> Result {
        self.send_app_cmd(Some(DeviceState::Tran), DeviceStatus::empty())
    }

    #[doc(alias = "GetScr")]
    fn send_scr(&mut self) -> Result<Scr> {
        self.send_transfer_app_cmd()?;
        self.read_to_work_buffer(application_index::SEND_SCR, 0)
            .map(|bytes| Scr(*bytes))
    }

    #[doc(alias = "GetSdStatus")]
    fn send_sd_status(&mut self) -> Result<SdStatus<'_>> {
        self.send_transfer_app_cmd()?;
        self.read_to_work_buffer(application_index::SD_STATUS, 0)
            .map(SdStatus)
    }

    #[doc(alias = "IssueCommandCheckSupportedFunction")]
    fn check_supported_functions(&mut self) -> Result<SwitchFunctionStatus<'_>> {
        self.read_to_work_buffer(index::SWITCH, CHECK_SUPPORTED_FUNCTIONS)
            .map(SwitchFunctionStatus)
    }

    /// Asks what a switch to `mode` would do, or does it.
    #[doc(alias = "IssueCommandSwitchAccessMode")]
    fn send_switch(&mut self, mode: AccessMode, set: bool) -> Result<SwitchFunctionStatus<'_>> {
        let argument = u32::from(set) << 31 | 0x00FF_FFF0 | mode as u32;
        self.read_to_work_buffer(index::SWITCH, argument)
            .map(SwitchFunctionStatus)
    }

    #[doc(alias = "StartupSdCardDevice")]
    fn start(&mut self) -> Result {
        let max_bus_width = self.kind.max_bus_width;
        let max_speed_mode = self.kind.max_speed_mode;

        self.host.startup(
            BusPower::V3_3,
            BusWidth::Bits1,
            SpeedMode::SdCardIdentification,
            false,
        )?;
        self.host.wait_us(1000);
        self.host.wait_clocks(74);

        self.go_idle_state()?;
        let is_before_version_2 = match self.send_if_cond() {
            Ok(()) => false,
            // Older cards do not know the command.
            Err(sdmmc::RESPONSE_TIMEOUT_ERROR) => true,
            Err(error) => return Err(error),
        };

        self.kind.rca = Some(0);
        let use_uhs_i = max_bus_width != BusWidth::Bits1
            && matches!(
                max_speed_mode,
                SpeedMode::SdCardSdr104 | SpeedMode::SdCardSdr50
            )
            && self.host.supports_tuning()
            && self.host.supports_bus_power(BusPower::V1_8);
        self.change_to_ready_state(is_before_version_2, use_uhs_i)?;

        self.info.cid = Some(self.all_send_cid()?);
        self.kind.rca = Some(self.receive_rca()?);
        let csd = self.send_csd()?;
        self.info.csd = Some(csd);
        self.info.capacity = Some(csd.sd_capacity()?);

        if !self.kind.is_uhs_i {
            self.host.set_speed_mode(SpeedMode::SdCardDefaultSpeed)?;
        }
        self.select_card()?;
        self.set_block_len_to_sector_size()?;
        self.disconnect_dat3_pull_up();

        let scr = self.send_scr()?;
        if max_bus_width != BusWidth::Bits1
            && scr.supports_four_bit_bus()
            && self.host.supports_bus_width(BusWidth::Bits4)
        {
            self.send_transfer_app_cmd()?;
            let command = Command::new(application_index::SET_BUS_WIDTH, 0x2, ResponseType::R1);
            self.issue_checked(&command, Some(DeviceState::Tran), DeviceStatus::empty())?;
            self.host.set_bus_width(BusWidth::Bits4);
        }

        if self.kind.is_uhs_i {
            self.extend_bus_speed_at_uhs_i(max_speed_mode)?;
        } else {
            if max_speed_mode != SpeedMode::SdCardDefaultSpeed && !scr.is_before_version_1_1() {
                self.extend_bus_speed()?;
            }
            self.send_sd_status()?;
        }

        self.host.set_power_saving(true);
        Ok(())
    }

    /// Checks that the card works with 3.3 V.
    fn send_if_cond(&mut self) -> Result {
        /// 2.7 to 3.6 V and a pattern that the card repeats.
        const ARGUMENT: u32 = 0x1AA;

        let command = Command::new(index::SEND_IF_COND, ARGUMENT, ResponseType::R7);
        let response = self.host.issue_command(&command, None)?.response.short();
        if response & 0xFFF != ARGUMENT {
            return Err(sdmmc::SD_CARD_VALIDATION_ERROR);
        }
        Ok(())
    }

    fn change_to_ready_state(&mut self, is_before_version_2: bool, use_uhs_i: bool) -> Result {
        // The answer still reports the unknown SEND_IF_COND command.
        let mut ignored = if is_before_version_2 {
            DeviceStatus::ILLEGAL_COMMAND
        } else {
            DeviceStatus::empty()
        };
        let command = Command::new(
            application_index::SD_SEND_OP_COND,
            op_cond_argument(is_before_version_2, use_uhs_i),
            ResponseType::R3,
        );

        let mut timeout = Timeout::new(&self.host, 3000);
        loop {
            self.send_app_cmd(None, ignored)?;
            ignored = DeviceStatus::empty();
            let ocr = self.host.issue_command(&command, None)?.response.short();
            if ocr & OCR_CARD_POWER_UP_STATUS != 0 {
                self.info.ocr = Some(ocr);
                self.info.is_high_capacity = Some(ocr & OCR_CARD_CAPACITY_STATUS != 0);
                self.kind.is_uhs_i = false;
                if use_uhs_i && ocr & OCR_SWITCHING_TO_1_8_V_ACCEPTED != 0 {
                    let command = Command::new(index::VOLTAGE_SWITCH, 0, ResponseType::R1);
                    self.issue_checked(&command, Some(DeviceState::Ready), DeviceStatus::empty())?;
                    self.host.switch_to_sdr12()?;
                    self.kind.is_uhs_i = true;
                }
                return Ok(());
            }
            if !timeout.update(&self.host) {
                return Err(sdmmc::SD_CARD_INITIALIZATION_SOFTWARE_TIMEOUT);
            }
            self.host.wait_us(1000);
        }
    }

    #[doc(alias = "ChangeToStbyStateAndGetRca")]
    fn receive_rca(&mut self) -> Result<u16> {
        let command = Command::new(index::SEND_RELATIVE_ADDR, 0, ResponseType::R6);
        let mut timeout = Timeout::new(&self.host, 1000);
        loop {
            let response = self.host.issue_command(&command, None)?.response.short();
            let rca = (response >> 16) as u16;
            if rca != 0 {
                return Ok(rca);
            }
            if !timeout.update(&self.host) {
                return Err(sdmmc::SD_CARD_GET_VALID_RCA_SOFTWARE_TIMEOUT);
            }
        }
    }

    /// Turns off the resistor that is only for card detection. The card works
    /// without that, so failures do not matter.
    #[doc(alias = "TryDisconnectDat3PullUpResistor")]
    fn disconnect_dat3_pull_up(&mut self) {
        if self.send_transfer_app_cmd().is_ok() {
            let command = Command::new(
                application_index::SET_CLEAR_CARD_DETECT,
                0,
                ResponseType::R1,
            );
            let _ = self.issue_checked(&command, Some(DeviceState::Tran), DeviceStatus::empty());
        }
        let _ = self.check_transfer_state();
    }

    fn switch_access_mode(&mut self, mode: AccessMode) -> Result {
        let status = self.send_switch(mode, false)?;
        if !status.has_selected(mode) {
            return Err(sdmmc::SD_CARD_CANNOT_SWITCH_ACCESS_MODE);
        }
        if status.max_current() >= CURRENT_LIMIT {
            return Err(sdmmc::SD_CARD_UNACCEPTABLE_CURRENT_CONSUMPTION);
        }
        if !self.send_switch(mode, true)?.has_selected(mode) {
            return Err(sdmmc::SD_CARD_FAILED_SWITCH_ACCESS_MODE);
        }
        Ok(())
    }

    fn extend_bus_speed_at_uhs_i(&mut self, max_speed_mode: SpeedMode) -> Result {
        if self.host.bus_width() != BusWidth::Bits4 {
            return Err(sdmmc::SD_CARD_NOT4_BIT_BUS_WIDTH_AT_UHS_I_MODE);
        }

        let status = self.check_supported_functions()?;
        let (access_mode, speed_mode) =
            if max_speed_mode == SpeedMode::SdCardSdr104 && status.supports(AccessMode::Sdr104) {
                (AccessMode::Sdr104, SpeedMode::SdCardSdr104)
            } else if status.supports(AccessMode::Sdr50) {
                (AccessMode::Sdr50, SpeedMode::SdCardSdr50)
            } else {
                return Err(sdmmc::SD_CARD_NOT_SUPPORT_SDR104_AND_SDR50);
            };

        self.switch_access_mode(access_mode)?;
        self.host.set_speed_mode(speed_mode)?;
        self.host.tune(speed_mode, index::SEND_TUNING_BLOCK)?;
        self.check_transfer_state()
    }

    #[doc(alias = "ExtendBusSpeedAtNonUhsIMode")]
    fn extend_bus_speed(&mut self) -> Result {
        if !self
            .check_supported_functions()?
            .supports(AccessMode::HighSpeed)
        {
            return Ok(());
        }
        self.switch_access_mode(AccessMode::HighSpeed)?;
        self.check_transfer_state()?;
        self.host.set_speed_mode(SpeedMode::SdCardHighSpeed)
    }
}

#[doc(alias = "GetSendOpCmdArgument")]
const fn op_cond_argument(is_before_version_2: bool, use_uhs_i: bool) -> u32 {
    const VOLTAGE_3_2_TO_3_3: u32 = 1 << 20;
    const SWITCH_TO_1_8_V: u32 = 1 << 24;
    const MAX_PERFORMANCE: u32 = 1 << 28;
    const HIGH_CAPACITY: u32 = 1 << 30;

    if is_before_version_2 {
        VOLTAGE_3_2_TO_3_3
    } else if use_uhs_i {
        VOLTAGE_3_2_TO_3_3 | MAX_PERFORMANCE | HIGH_CAPACITY | SWITCH_TO_1_8_V
    } else {
        VOLTAGE_3_2_TO_3_3 | MAX_PERFORMANCE | HIGH_CAPACITY
    }
}
