// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use ams_results::{Error, Result, sdmmc};

use crate::{
    Buffer, BusWidth, Command, Csd, DEVICE_CID_SIZE, DeviceState, DeviceStatus, ErrorInfo,
    HostController, Logger, ResponseType, SECTOR_SIZE, SpeedMode, Transfer, index,
};

/// The part of a device that depends on its kind.
#[doc(hidden)]
pub trait Kind: Sized {
    const IS_MMC: bool = false;

    /// Returns the address of the device on the bus.
    fn rca(&self) -> u16;
    /// Forgets what is known about the device.
    fn reset(&mut self) {}

    /// Runs before [`HostController::initialize`].
    fn initialize(&mut self) {}
    /// Runs after [`HostController::finalize`].
    fn finalize(&mut self) {}
    /// Checks whether there is a device before the activation starts.
    fn prepare_activation<H: HostController>(_: &mut Device<'_, H, Self>) -> Result {
        Ok(())
    }
    fn activate<H: HostController>(device: &mut Device<'_, H, Self>) -> Result;
    fn transfer<H: HostController>(
        device: &mut Device<'_, H, Self>,
        sector: u32,
        buffer: Buffer<'_>,
    ) -> Result;
    /// Turns the device off and on again.
    fn restart<H: HostController>(device: &mut Device<'_, H, Self>) -> Result;
    #[doc(alias = "GetSpeedMode")]
    fn speed_mode<H: HostController>(device: &mut Device<'_, H, Self>) -> Result<SpeedMode>;
}

/// What the device told about itself.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Info {
    pub ocr: Option<u32>,
    pub cid: Option<[u8; DEVICE_CID_SIZE]>,
    pub csd: Option<Csd>,
    /// In sectors.
    pub capacity: Option<u32>,
    /// Whether addresses are in sectors instead of bytes.
    pub is_high_capacity: Option<bool>,
}

/// A device on the bus of the controller `H`.
///
/// See the aliases [`Mmc`](crate::Mmc), [`SdCard`](crate::SdCard) and
/// [`GcAsic`](crate::GcAsic) for the kinds.
#[doc(alias = "BaseDeviceAccessor")]
pub struct Device<'a, H, K> {
    pub(crate) host: H,
    pub(crate) kind: K,
    pub(crate) info: Info,
    pub(crate) work_buffer: &'a mut [u8],
    logger: Option<&'a mut Logger>,
    pub(crate) errors: ErrorInfo,
    is_initialized: bool,
    is_active: bool,
    is_awake: bool,
}

impl<H, K> fmt::Debug for Device<'_, H, K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Device")
            .field("info", &self.info)
            .field("errors", &self.errors)
            .field("is_active", &self.is_active)
            .field("is_awake", &self.is_awake)
            .finish_non_exhaustive()
    }
}

impl<'a, H: HostController, K: Kind> Device<'a, H, K> {
    pub(crate) const fn from_parts(host: H, kind: K, work_buffer: &'a mut [u8]) -> Self {
        Self {
            host,
            kind,
            info: Info {
                ocr: None,
                cid: None,
                csd: None,
                capacity: None,
                is_high_capacity: None,
            },
            work_buffer,
            logger: None,
            errors: ErrorInfo {
                activation_failures: 0,
                activation_error_corrections: 0,
                read_write_failures: 0,
                read_write_error_corrections: 0,
            },
            is_initialized: false,
            is_active: false,
            is_awake: true,
        }
    }

    /// Writes failures to a log. [`Self::take_error_info`] returns it.
    #[must_use]
    pub fn with_logger(mut self, logger: &'a mut Logger) -> Self {
        self.logger = Some(logger);
        self
    }

    pub const fn host(&self) -> &H {
        &self.host
    }

    /// Returns the controller, for example to register buffers or to change
    /// the interval for checks of transfers.
    pub const fn host_mut(&mut self) -> &mut H {
        &mut self.host
    }

    pub fn initialize(&mut self) {
        if !self.is_initialized {
            self.kind.initialize();
            self.host.initialize();
            self.is_initialized = true;
        }
    }

    pub fn finalize(&mut self) {
        if self.is_initialized {
            self.is_initialized = false;
            self.deactivate();
            self.host.finalize();
            self.kind.finalize();
        }
    }

    /// Turns on the device and finds its fastest working settings.
    pub fn activate(&mut self) -> Result {
        if !self.is_awake {
            return Err(sdmmc::NOT_AWAKENED);
        }
        if self.is_active {
            return Ok(());
        }

        K::prepare_activation(self)?;
        if let Err(error) = K::activate(self) {
            self.errors.activation_failures += 1;
            return Err(error);
        }
        self.is_active = true;
        Ok(())
    }

    pub fn deactivate(&mut self) {
        if self.is_active {
            self.host.shutdown();
            self.is_active = false;
            self.info = Info::default();
            self.kind.reset();
        }
    }

    pub const fn is_active(&self) -> bool {
        self.is_active
    }

    /// Reads whole sectors.
    ///
    /// # Panics
    ///
    /// Panics if the size of the buffer is not a multiple of [`SECTOR_SIZE`] or
    /// if it is not aligned to [`BUFFER_ALIGNMENT`](crate::BUFFER_ALIGNMENT).
    pub fn read(&mut self, sector: u32, buffer: &mut [u8]) -> Result {
        self.read_write(sector, Buffer::FromDevice(buffer))
    }

    /// Writes whole sectors.
    ///
    /// # Panics
    ///
    /// Panics if the size of the buffer is not a multiple of [`SECTOR_SIZE`] or
    /// if it is not aligned to [`BUFFER_ALIGNMENT`](crate::BUFFER_ALIGNMENT).
    /// Panics if `sector` is not a multiple of 32 for an eMMC.
    pub fn write(&mut self, sector: u32, buffer: &[u8]) -> Result {
        self.read_write(sector, Buffer::ToDevice(buffer))
    }

    fn read_write(&mut self, sector: u32, buffer: Buffer<'_>) -> Result {
        assert!(buffer.as_slice().len().is_multiple_of(SECTOR_SIZE));
        self.check_accessible()?;
        K::transfer(self, sector, buffer).inspect_err(|_| self.errors.read_write_failures += 1)
    }

    /// Returns how the bus is configured and whether it works.
    pub fn check_connection(&self) -> Result<(SpeedMode, BusWidth)> {
        self.check_accessible()?;
        self.host.internal_status()?;
        Ok((self.host.speed_mode(), self.host.bus_width()))
    }

    /// Asks the device for its speed mode.
    #[doc(alias = "GetDeviceSpeedMode")]
    pub fn speed_mode(&mut self) -> Result<SpeedMode> {
        K::speed_mode(self)
    }

    /// Returns the number of sectors.
    #[doc(alias = "GetDeviceMemoryCapacity")]
    pub fn memory_capacity(&self) -> Result<u32> {
        self.check_accessible()?;
        Ok(self.capacity())
    }

    pub fn device_status(&mut self) -> Result<DeviceStatus> {
        self.check_accessible()?;
        self.send_status(DeviceStatus::empty())
    }

    /// Returns the operating conditions.
    ///
    /// # Panics
    ///
    /// Panics if the device has no such register.
    pub fn ocr(&self) -> Result<u32> {
        self.check_accessible()?;
        Ok(self.info.ocr.expect("the device has no OCR"))
    }

    /// Returns the address of the device on the bus.
    pub fn rca(&self) -> Result<u16> {
        self.check_accessible()?;
        Ok(self.kind.rca())
    }

    /// Returns the identification of the device, least significant byte first
    /// and without the checksum.
    ///
    /// # Panics
    ///
    /// Panics if the device has no such register.
    #[doc(alias = "GetDeviceCid")]
    pub fn cid(&self) -> Result<[u8; DEVICE_CID_SIZE]> {
        self.check_accessible()?;
        Ok(self.info.cid.expect("the device has no CID"))
    }

    /// # Panics
    ///
    /// Panics if the device has no such register.
    #[doc(alias = "GetDeviceCsd")]
    pub fn csd(&self) -> Result<Csd> {
        self.check_accessible()?;
        Ok(self.info.csd.expect("the device has no CSD"))
    }

    /// Returns and clears the failure counts and the log.
    ///
    /// `log` gets a zero terminated text with the newest entry first. The
    /// second value is its size with the zero byte, or zero if there is no log.
    #[doc(alias = "GetAndClearErrorInfo")]
    pub fn take_error_info(&mut self, log: &mut [u8]) -> (ErrorInfo, usize) {
        let size = match &mut self.logger {
            Some(logger) if !log.is_empty() && !logger.is_empty() => {
                logger.push_time();
                logger.take(log)
            }
            _ => 0,
        };
        (core::mem::take(&mut self.errors), size)
    }

    #[doc(alias = "PushErrorLog")]
    pub(crate) fn log(&mut self, text: fmt::Arguments<'_>) {
        if let Some(logger) = &mut self.logger {
            logger.push(text);
        }
    }

    #[doc(alias = "PushErrorTimeStamp")]
    pub(crate) fn log_time(&mut self) {
        if let Some(logger) = &mut self.logger {
            logger.push_time();
        }
    }

    /// Logs the settings that were used to start the device.
    pub(crate) fn log_startup(&mut self, width: BusWidth, mode: SpeedMode, result: Result) {
        self.log(format_args!(
            "S {} {}:{:X}",
            width as u32,
            mode as u32,
            Error::raw_result(result)
        ));
    }

    pub(crate) fn check_accessible(&self) -> Result {
        if !self.is_awake {
            return Err(sdmmc::NOT_AWAKENED);
        }
        if !self.is_active {
            return Err(sdmmc::NOT_ACTIVATED);
        }
        self.host.check_removed()
    }

    pub(crate) const fn is_awake(&self) -> bool {
        self.is_awake
    }

    pub(crate) const fn set_awake(&mut self, is_awake: bool) {
        self.is_awake = is_awake;
    }

    /// Returns whether the controller has a state to keep during sleep.
    pub(crate) fn is_host_in_use(&self) -> bool {
        self.is_active && !self.host.is_removed()
    }

    fn capacity(&self) -> u32 {
        self.info.capacity.expect("the device is active")
    }

    /// Converts a sector to the address for commands.
    pub(crate) fn address(&self, sector: u32) -> u32 {
        if self.info.is_high_capacity.expect("the device is active") {
            sector
        } else {
            sector.wrapping_mul(SECTOR_SIZE as u32)
        }
    }

    pub(crate) fn check_status(&self, status: DeviceStatus) -> Result {
        status.check(K::IS_MMC)
    }

    /// Issues a command that returns the device status, and checks that.
    #[doc(alias = "IssueCommandAndCheckR1")]
    pub(crate) fn issue_checked(
        &mut self,
        command: &Command,
        expected: Option<DeviceState>,
        ignored: DeviceStatus,
    ) -> Result<DeviceStatus> {
        let completion = self.host.issue_command(command, None)?;
        let status = DeviceStatus::from_bits_retain(completion.response.short()) - ignored;
        self.check_status(status)?;
        if expected.is_some_and(|expected| status.state() != expected) {
            return Err(sdmmc::UNEXPECTED_DEVICE_STATE);
        }
        Ok(status)
    }

    /// Issues a command that reads one block into the start of the work buffer.
    pub(crate) fn read_to_work_buffer<const SIZE: usize>(
        &mut self,
        index: u8,
        argument: u32,
    ) -> Result<&[u8; SIZE]> {
        let buffer = &mut self.work_buffer[..SIZE];
        let completion = self.host.issue_command(
            &Command::new(index, argument, ResponseType::R1),
            Some(Transfer::single(Buffer::FromDevice(buffer))),
        )?;
        self.check_status(DeviceStatus::from_bits_retain(completion.response.short()))?;
        Ok(self
            .work_buffer
            .first_chunk()
            .expect("the transfer used that much"))
    }

    pub(crate) fn go_idle_state(&mut self) -> Result {
        let command = Command::new(index::GO_IDLE_STATE, 0, ResponseType::R0);
        self.host.issue_command(&command, None).map(drop)
    }

    pub(crate) fn all_send_cid(&mut self) -> Result<[u8; DEVICE_CID_SIZE]> {
        let command = Command::new(index::ALL_SEND_CID, 0, ResponseType::R2);
        Ok(self.host.issue_command(&command, None)?.response.long())
    }

    fn rca_argument(&self) -> u32 {
        u32::from(self.kind.rca()) << 16
    }

    pub(crate) fn select_card(&mut self) -> Result {
        let command = Command::with_busy(index::SELECT_CARD, self.rca_argument());
        self.issue_checked(&command, None, DeviceStatus::empty())
            .map(drop)
    }

    pub(crate) fn send_csd(&mut self) -> Result<Csd> {
        let command = Command::new(index::SEND_CSD, self.rca_argument(), ResponseType::R2);
        Ok(Csd(self
            .host
            .issue_command(&command, None)?
            .response
            .long()))
    }

    pub(crate) fn send_app_cmd(
        &mut self,
        expected: Option<DeviceState>,
        ignored: DeviceStatus,
    ) -> Result {
        let command = Command::new(index::APP_CMD, self.rca_argument(), ResponseType::R1);
        let completion = self.host.issue_command(&command, None)?;
        let status = DeviceStatus::from_bits_retain(completion.response.short()) - ignored;
        self.check_status(status)?;
        if !status.contains(DeviceStatus::APP_CMD) {
            return Err(sdmmc::UNEXPECTED_SD_CARD_ACMD_DISABLED);
        }
        if expected.is_some_and(|expected| status.state() != expected) {
            return Err(sdmmc::UNEXPECTED_DEVICE_STATE);
        }
        Ok(())
    }

    pub(crate) fn send_status(&mut self, ignored: DeviceStatus) -> Result<DeviceStatus> {
        let command = Command::new(index::SEND_STATUS, self.rca_argument(), ResponseType::R1);
        self.issue_checked(&command, Some(DeviceState::Tran), ignored)
    }

    pub(crate) fn check_transfer_state(&mut self) -> Result {
        self.send_status(DeviceStatus::empty()).map(drop)
    }

    pub(crate) fn set_block_len_to_sector_size(&mut self) -> Result {
        let command = Command::new(index::SET_BLOCK_LEN, SECTOR_SIZE as u32, ResponseType::R1);
        self.issue_checked(&command, Some(DeviceState::Tran), DeviceStatus::empty())
            .map(drop)
    }

    /// Ends a transfer that failed with `error` and finds the best error to
    /// return for it.
    pub(crate) fn stop_failed_transfer(&mut self, error: Error, ignored: DeviceStatus) -> Error {
        if let Err(removed) = self.host.check_removed() {
            return removed;
        }

        let mut result = error;
        if let Ok(status) = self.host.issue_stop_transmission_command()
            && let Err(error) = self.check_status(DeviceStatus::from_bits_retain(status) - ignored)
        {
            result = error;
        }

        if let Err(removed) = self.host.check_removed() {
            return removed;
        }

        // An error that the device reports says more than one of the bus.
        if let Err(error) = self.send_status(ignored)
            && sdmmc::DEVICE_STATUS_HAS_ERROR.contains(error)
            && !sdmmc::DEVICE_STATUS_HAS_ERROR.contains(result)
        {
            result = error;
        }
        result
    }

    /// Returns the errors that are normal after reading the last sector.
    fn ignored_after_transfer(&self, sector: u32, count: u32, is_read: bool) -> DeviceStatus {
        if is_read && sector.wrapping_add(count) == self.capacity() {
            DeviceStatus::ADDRESS_OUT_OF_RANGE
        } else {
            DeviceStatus::empty()
        }
    }

    #[doc(alias = "IssueCommandMultipleBlock")]
    fn transfer_blocks(&mut self, sector: u32, buffer: Buffer<'_>) -> Result<u32> {
        let is_read = buffer.is_read();
        let index = if is_read {
            index::READ_MULTIPLE_BLOCK
        } else {
            index::WRITE_MULTIPLE_BLOCK
        };
        let command = Command::new(index, self.address(sector), ResponseType::R1);
        let completion = self
            .host
            .issue_command(&command, Some(Transfer::blocks(buffer, SECTOR_SIZE)))
            .map_err(|error| self.stop_failed_transfer(error, DeviceStatus::ILLEGAL_COMMAND))?;

        self.check_status(DeviceStatus::from_bits_retain(completion.response.short()))?;
        let ignored = self.ignored_after_transfer(sector, completion.block_count, is_read);
        self.check_status(DeviceStatus::from_bits_retain(completion.stop_response) - ignored)?;
        Ok(completion.block_count)
    }

    /// Transfers as many sectors as possible with one command and returns their
    /// number.
    #[doc(alias = "ReadWriteSingle")]
    pub(crate) fn transfer_once(&mut self, sector: u32, buffer: Buffer<'_>) -> Result<u32> {
        let is_read = buffer.is_read();
        let count = self.transfer_blocks(sector, buffer)?;
        let ignored = self.ignored_after_transfer(sector, count, is_read);
        self.send_status(ignored)?;
        Ok(count)
    }

    /// Transfers all sectors and tries again after failures.
    ///
    /// Every command starts at a multiple of `alignment`.
    #[doc(alias = "ReadWriteMultiple")]
    pub(crate) fn transfer_all(
        &mut self,
        sector: u32,
        mut buffer: Buffer<'_>,
        alignment: Option<u32>,
    ) -> Result {
        let mut sector = sector;
        let mut start = 0;
        let end = buffer.as_slice().len();
        while start < end {
            let mut count =
                u32::try_from((end - start) / SECTOR_SIZE).expect("sector numbers have 32 bits");
            if let Some(alignment) = alignment {
                assert!(sector.is_multiple_of(alignment));
                let max = self.host.max_transfer_blocks();
                if count > max {
                    count = max - max % alignment;
                }
            }

            let range = start..start + count as usize * SECTOR_SIZE;
            let done = self.transfer_with_retries(sector, count, buffer.slice(range))?;
            sector += done;
            start += done as usize * SECTOR_SIZE;
        }
        Ok(())
    }

    fn transfer_with_retries(
        &mut self,
        sector: u32,
        count: u32,
        mut buffer: Buffer<'_>,
    ) -> Result<u32> {
        let direction = if buffer.is_read() { 'R' } else { 'W' };
        let size = buffer.as_slice().len();

        for _ in 0..2 {
            match self.transfer_once(sector, buffer.slice(0..size)) {
                Ok(done) => return Ok(done),
                Err(error) => {
                    self.host.check_removed()?;
                    self.log(format_args!(
                        "{direction} {sector:X} {count:X}:{:X}",
                        error.raw()
                    ));
                }
            }
        }

        K::restart(self)?;
        let result = self.transfer_once(sector, buffer);
        self.log(format_args!(
            "{direction} {sector:X} {count:X}:{:X}",
            Error::raw_result(result.map(drop))
        ));
        self.log_time();
        if result.is_ok() {
            self.errors.read_write_error_corrections += 1;
        }
        result
    }
}
