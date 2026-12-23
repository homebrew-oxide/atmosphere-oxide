// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The part of the controller that follows the SD host controller standard.

use core::sync::atomic::{Ordering, compiler_fence};

use ams_dd::DeviceVirtualAddress;
use ams_reg::Registers;
use ams_results::{Error, Result, sdmmc};
use ams_tegra::{Power, Switch};
use ams_util::align::align_down_u64;

use super::Controller;
use crate::registers::*;
use crate::timeout::Timeout;
use crate::{
    BUFFER_ALIGNMENT, BusPower, BusWidth, Command, Completion, Environment, HostController,
    Response, ResponseType, Transfer, Wakeup, index,
};

const REACTION_TIMEOUT_MS: u32 = 2000;
const COMMAND_TIMEOUT_MS: u32 = 2000;
const BUSY_TIMEOUT_MS: u32 = 2000;
pub(super) const DEFAULT_CHECK_TRANSFER_INTERVAL_MS: u32 = 1500;

/// The clocks that a device needs before and after a command.
const COMMAND_GAP_CLOCKS: u32 = 8;

/// A buffer and the address that it has for the controller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "BufferInfo")]
pub(super) struct DeviceBuffer {
    pub address: usize,
    pub size: usize,
    pub device_address: DeviceVirtualAddress,
}

impl<E: Environment> Controller<E> {
    /// Makes sure that earlier writes took effect.
    #[doc(alias = "EnsureControl")]
    pub(super) fn read_back(&self) {
        self.registers().read(CLOCK_CONTROL);
    }

    pub(super) fn is_bus_clock_running(&self) -> bool {
        self.registers().has(
            CLOCK_CONTROL,
            CLOCK_CONTROL_SD_CLOCK_ENABLE.value(Switch::Enable),
        )
    }

    pub(super) fn set_bus_clock(&self, enable: bool) {
        let value = if enable {
            Switch::Enable
        } else {
            Switch::Disable
        };
        self.registers()
            .modify(CLOCK_CONTROL, CLOCK_CONTROL_SD_CLOCK_ENABLE.value(value));
    }

    /// # Panics
    ///
    /// Panics if the controller cannot use 64-bit addresses.
    pub(super) fn enable_internal_clock(&self) -> Result {
        let registers = self.registers();
        registers.modify(
            CLOCK_CONTROL,
            CLOCK_CONTROL_INTERNAL_CLOCK_ENABLE.value(InternalClock::Oscillate),
        );
        self.read_back();

        let mut timeout = Timeout::new(&self.environment, REACTION_TIMEOUT_MS);
        while registers.get(CLOCK_CONTROL, CLOCK_CONTROL_INTERNAL_CLOCK_STABLE) != Ready::Ready {
            if !timeout.update(&self.environment) {
                return Err(sdmmc::INTERNAL_CLOCK_STABLE_SOFTWARE_TIMEOUT);
            }
        }

        registers.modify(
            HOST_CONTROL2,
            HOST_CONTROL2_PRESET_VALUE_ENABLE.value(PresetValue::HostDriver),
        );
        registers.modify(
            CLOCK_CONTROL,
            CLOCK_CONTROL_CLOCK_GENERATOR_SELECT.value(ClockGenerator::DividedClock),
        );
        registers.modify(
            HOST_CONTROL2,
            HOST_CONTROL2_HOST_VERSION_4_ENABLE.value(HostVersion::Version4),
        );

        assert!(registers.get(
            CAPABILITIES,
            CAPABILITIES_64_BIT_SYSTEM_ADDRESS_SUPPORT_FOR_V3
        ));
        registers.modify(
            HOST_CONTROL2,
            HOST_CONTROL2_64_BIT_ADDRESSING.value(Addressing::Bits64),
        );

        registers.modify(HOST_CONTROL, HOST_CONTROL_DMA_SELECT.value(DmaSelect::Sdma));

        // The longest one, 2^27 clocks.
        registers.modify(
            TIMEOUT_CONTROL,
            TIMEOUT_CONTROL_DATA_TIMEOUT_COUNTER.value(0b1110),
        );
        Ok(())
    }

    pub(super) fn set_bus_power(&self, bus_power: BusPower) {
        assert!(self.supports_bus_power(bus_power));

        let registers = self.registers();
        let voltage = match bus_power {
            BusPower::Off => {
                registers.modify(
                    POWER_CONTROL,
                    POWER_CONTROL_SD_BUS_POWER_FOR_VDD1.value(Power::Off),
                );
                return;
            }
            BusPower::V1_8 => BusVoltage::V1_8,
            BusPower::V3_3 => BusVoltage::V3_3,
        };
        registers.modify(
            POWER_CONTROL,
            POWER_CONTROL_SD_BUS_VOLTAGE_SELECT_FOR_VDD1.value(voltage),
        );
        registers.modify(
            POWER_CONTROL,
            POWER_CONTROL_SD_BUS_POWER_FOR_VDD1.value(Power::On),
        );
    }

    pub(super) fn read_bus_power(&self) -> BusPower {
        let value = self.registers().read(POWER_CONTROL);
        if POWER_CONTROL_SD_BUS_POWER_FOR_VDD1.get(value) == Power::Off {
            return BusPower::Off;
        }
        match POWER_CONTROL_SD_BUS_VOLTAGE_SELECT_FOR_VDD1.get(value) {
            BusVoltage::V1_8 => BusPower::V1_8,
            BusVoltage::V3_3 => BusPower::V3_3,
            voltage => panic!("unexpected bus voltage {voltage:?}"),
        }
    }

    pub(super) fn write_bus_width(&self, bus_width: BusWidth) {
        assert!(self.supports_bus_width(bus_width));

        let registers = self.registers();
        let extended = match bus_width {
            BusWidth::Bits8 => ExtendedDataWidth::EightBit,
            BusWidth::Bits1 | BusWidth::Bits4 => {
                let width = if bus_width == BusWidth::Bits4 {
                    DataWidth::FourBit
                } else {
                    DataWidth::OneBit
                };
                registers.modify(HOST_CONTROL, HOST_CONTROL_DATA_TRANSFER_WIDTH.value(width));
                ExtendedDataWidth::UseDataTransferWidth
            }
        };
        registers.modify(
            HOST_CONTROL,
            HOST_CONTROL_EXTENDED_DATA_TRANSFER_WIDTH.value(extended),
        );
    }

    pub(super) fn read_bus_width(&self) -> BusWidth {
        let value = self.registers().read(HOST_CONTROL);
        if HOST_CONTROL_EXTENDED_DATA_TRANSFER_WIDTH.get(value) == ExtendedDataWidth::EightBit {
            BusWidth::Bits8
        } else if HOST_CONTROL_DATA_TRANSFER_WIDTH.get(value) == DataWidth::FourBit {
            BusWidth::Bits4
        } else {
            BusWidth::Bits1
        }
    }

    pub(super) fn apply_power_saving(&mut self, enable: bool) {
        self.is_power_saving = enable;
        if enable {
            if self.is_bus_clock_running() {
                self.set_bus_clock(false);
            }
        } else if self.is_device_clock_enabled && !self.is_bus_clock_running() {
            self.set_bus_clock(true);
        }
    }

    pub(super) fn start_device_clock(&mut self) {
        if !self.is_power_saving && !self.is_bus_clock_running() {
            self.set_bus_clock(true);
        }
        self.is_device_clock_enabled = true;
    }

    pub(super) fn stop_device_clock(&mut self) {
        self.is_device_clock_enabled = false;
        self.set_bus_clock(false);
    }

    fn enable_interrupt_status(&self) {
        let registers = self.registers();
        registers.modify(NORMAL_INT_ENABLE, normal_interrupts(Interrupt::Enabled));
        registers.modify(ERROR_INT_ENABLE, error_interrupts(Interrupt::Enabled));

        // Upstream writes both registers twice to be sure that they take.
        registers.write(NORMAL_INT_ENABLE, registers.read(NORMAL_INT_ENABLE));
        registers.write(ERROR_INT_ENABLE, registers.read(ERROR_INT_ENABLE));

        if self.environment.interrupt().is_some() {
            self.clear_interrupt();
            registers.modify(NORMAL_SIGNAL_ENABLE, normal_interrupts(Interrupt::Enabled));
            registers.modify(ERROR_SIGNAL_ENABLE, error_interrupts(Interrupt::Enabled));
        }
    }

    fn disable_interrupt_status(&self) {
        let registers = self.registers();
        if self.environment.interrupt().is_some() {
            registers.modify(NORMAL_SIGNAL_ENABLE, normal_interrupts(Interrupt::Masked));
            registers.modify(ERROR_SIGNAL_ENABLE, error_interrupts(Interrupt::Masked));
        }
        registers.modify(NORMAL_INT_ENABLE, normal_interrupts(Interrupt::Masked));
        registers.modify(ERROR_INT_ENABLE, error_interrupts(Interrupt::Masked));
    }

    pub(super) fn clear_interrupt(&self) {
        if let Some(interrupt) = self.environment.interrupt() {
            self.read_back();
            interrupt.clear();
        }
    }

    fn device_address(&self, address: usize, size: usize) -> u64 {
        if !E::USE_DEVICE_VIRTUAL_ADDRESS {
            return address as u64;
        }
        self.buffers
            .iter()
            .flatten()
            .find(|buffer| {
                buffer.address <= address && address + size <= buffer.address + buffer.size
            })
            .map(|buffer| buffer.device_address + (address - buffer.address) as u64)
            .expect("the buffer is not registered")
    }

    fn write_dma_address(&self, address: u64) {
        let registers = self.registers();
        registers.write(ADMA_ADDRESS, address as u32);
        registers.write(UPPER_ADMA_ADDRESS, (address >> 32) as u32);
    }

    /// Sets up a transfer of the first `block_count` blocks.
    fn set_transfer(&mut self, transfer: &mut Transfer<'_>, block_count: u16) {
        let block_size = transfer.block_size;
        assert!(block_size <= MAX_BLOCK_SIZE);

        let size = block_size * usize::from(block_count);
        let address = self.device_address(transfer.buffer.expose_address(), size);
        assert!(address.is_multiple_of(BUFFER_ALIGNMENT as u64));

        self.write_dma_address(address);
        self.next_dma_address =
            align_down_u64(address + SDMA_BUFFER_BOUNDARY, SDMA_BUFFER_BOUNDARY);

        let registers = self.registers();
        registers.write_fields(
            BLOCK_SIZE,
            BLOCK_SIZE_SDMA_BUFFER_BOUNDARY.value(SdmaBufferBoundary::Kib512)
                | BLOCK_SIZE_TRANSFER_BLOCK_SIZE.value(block_size as u32),
        );
        registers.write(BLOCK_COUNT, block_count);

        let (count, select, auto_command) = if transfer.is_multi_block {
            (
                Switch::Enable,
                BlockSelect::MultiBlock,
                AutoCommand::Cmd12Enable,
            )
        } else {
            (
                Switch::Disable,
                BlockSelect::SingleBlock,
                AutoCommand::Disable,
            )
        };
        let direction = if transfer.buffer.is_read() {
            DataDirection::Read
        } else {
            DataDirection::Write
        };
        registers.write_fields(
            TRANSFER_MODE,
            TRANSFER_MODE_DMA_ENABLE.value(Switch::Enable)
                | TRANSFER_MODE_BLOCK_COUNT_ENABLE.value(count)
                | TRANSFER_MODE_MULTI_BLOCK_SELECT.value(select)
                | TRANSFER_MODE_DATA_TRANSFER_DIRECTION.value(direction)
                | TRANSFER_MODE_AUTO_CMD_ENABLE.value(auto_command),
        );
    }

    /// # Panics
    ///
    /// Panics if the bus has only one data line.
    pub(super) fn set_transfer_for_tuning(&self) {
        let block_size = match self.read_bus_width() {
            BusWidth::Bits4 => 64,
            BusWidth::Bits8 => 128,
            BusWidth::Bits1 => panic!("cannot tune a bus with one data line"),
        };
        let registers = self.registers();
        registers.write_fields(BLOCK_SIZE, BLOCK_SIZE_TRANSFER_BLOCK_SIZE.value(block_size));
        registers.write(BLOCK_COUNT, 1);
        registers.write_fields(
            TRANSFER_MODE,
            TRANSFER_MODE_DATA_TRANSFER_DIRECTION.value(DataDirection::Read),
        );
    }

    pub(super) fn set_command(&self, command: &Command, has_data: bool) {
        assert!(command.index <= MAX_COMMAND_INDEX);

        let (length, check_crc, check_index) = match command.response {
            ResponseType::R0 => (ResponseLength::None, Switch::Disable, Switch::Disable),
            ResponseType::R1 | ResponseType::R6 | ResponseType::R7 => {
                let length = if command.is_busy {
                    ResponseLength::Bits48CheckBusy
                } else {
                    ResponseLength::Bits48
                };
                (length, Switch::Enable, Switch::Enable)
            }
            ResponseType::R2 => (ResponseLength::Bits136, Switch::Enable, Switch::Disable),
            ResponseType::R3 => (ResponseLength::Bits48, Switch::Disable, Switch::Disable),
        };
        let data = if has_data {
            DataPresent::Data
        } else {
            DataPresent::NoData
        };

        // Writing the command starts it, so it comes last.
        let registers = self.registers();
        registers.write(ARGUMENT, command.argument);
        registers.write_fields(
            COMMAND,
            COMMAND_RESPONSE_TYPE.value(length)
                | COMMAND_CRC_CHECK.value(check_crc)
                | COMMAND_INDEX_CHECK.value(check_index)
                | COMMAND_DATA_PRESENT.value(data)
                | COMMAND_COMMAND_INDEX.value(command.index.into()),
        );
    }

    #[doc(alias = "AbortTransaction")]
    pub(super) fn reset_command_and_data_lines(&self) -> Result {
        let registers = self.registers();
        registers.modify(
            SOFTWARE_RESET,
            SOFTWARE_RESET_FOR_CMD.value(Reset::Reset) | SOFTWARE_RESET_FOR_DAT.value(Reset::Reset),
        );
        self.read_back();

        let is_done =
            SOFTWARE_RESET_FOR_CMD.value(Reset::Work) | SOFTWARE_RESET_FOR_DAT.value(Reset::Work);
        let mut timeout = Timeout::new(&self.environment, REACTION_TIMEOUT_MS);
        loop {
            self.check_removed()?;
            if registers.has(SOFTWARE_RESET, is_done) {
                return Ok(());
            }
            if !timeout.update(&self.environment) {
                return Err(sdmmc::ABORT_TRANSACTION_SOFTWARE_TIMEOUT);
            }
        }
    }

    /// Stops what the controller does because of `error`.
    ///
    /// It does not matter whether this works, because the caller already has a
    /// better error.
    pub(super) fn abort(&self, error: Error) -> Error {
        let _ = self.reset_command_and_data_lines();
        error
    }

    #[doc(alias = "WaitWhileCommandInhibit")]
    pub(super) fn wait_until_ready(&self, needs_data_lines: bool) -> Result {
        self.read_back();
        self.wait_for_present_state(
            PRESENT_STATE_COMMAND_INHIBIT_CMD.value(Inhibit::Ready),
            REACTION_TIMEOUT_MS,
            sdmmc::COMMAND_INHIBIT_CMD_SOFTWARE_TIMEOUT,
        )?;
        if needs_data_lines {
            self.wait_for_present_state(
                PRESENT_STATE_COMMAND_INHIBIT_DAT.value(Inhibit::Ready),
                REACTION_TIMEOUT_MS,
                sdmmc::COMMAND_INHIBIT_DAT_SOFTWARE_TIMEOUT,
            )?;
        }
        Ok(())
    }

    fn wait_while_busy(&self) -> Result {
        self.read_back();
        self.wait_for_present_state(
            PRESENT_STATE_DAT0_LINE_SIGNAL_LEVEL.value(Level::High),
            BUSY_TIMEOUT_MS,
            sdmmc::BUSY_SOFTWARE_TIMEOUT,
        )
    }

    fn wait_for_present_state(
        &self,
        state: ams_reg::FieldSet<Sdmmc>,
        timeout_ms: u32,
        error: Error,
    ) -> Result {
        let mut timeout = Timeout::new(&self.environment, timeout_ms);
        loop {
            self.check_removed()?;
            if self.registers().has(PRESENT_STATE, state) {
                return Ok(());
            }
            if !timeout.update(&self.environment) {
                return Err(self.abort(error));
            }
        }
    }

    /// Returns the normal interrupt status if any of the waited bits is set and
    /// acknowledges those.
    fn check_and_clear_interrupt_status(&self, waited: u16) -> Result<u16> {
        let registers = self.registers();
        let normal = registers.read(NORMAL_INT_STATUS);
        let error = registers.read(ERROR_INT_STATUS);
        let auto_command_error = registers.read(ACMD12_ERR);

        if !NORMAL_INTERRUPT_STATUS_ERROR_INTERRUPT.get(normal) {
            if normal & waited == 0 {
                return Err(sdmmc::NO_WAITED_INTERRUPT);
            }
            registers.write(NORMAL_INT_STATUS, normal & waited);
            return Ok(normal);
        }

        registers.write(ERROR_INT_STATUS, error);
        Err(error_from_status(error, auto_command_error))
    }

    fn wait_command_complete(&self) -> Result {
        let waited = NORMAL_INTERRUPT_STATUS_COMMAND_COMPLETE.mask() as u16;

        if let Some(interrupt) = self.environment.interrupt() {
            self.read_back();
            return match interrupt.wait(COMMAND_TIMEOUT_MS) {
                Wakeup::Interrupt => {
                    let result = self.check_and_clear_interrupt_status(waited);
                    self.clear_interrupt();
                    result.map(|_| ()).map_err(|error| self.abort(error))
                }
                Wakeup::Removed => Err(sdmmc::DEVICE_REMOVED),
                Wakeup::Timeout => Err(self.abort(sdmmc::COMMAND_COMPLETE_SOFTWARE_TIMEOUT)),
            };
        }

        self.read_back();
        let mut timeout = Timeout::new(&self.environment, COMMAND_TIMEOUT_MS);
        loop {
            match self.check_and_clear_interrupt_status(waited) {
                Ok(_) => return Ok(()),
                Err(sdmmc::NO_WAITED_INTERRUPT) => {
                    if !timeout.update(&self.environment) {
                        return Err(self.abort(sdmmc::COMMAND_COMPLETE_SOFTWARE_TIMEOUT));
                    }
                }
                Err(error) => return Err(self.abort(error)),
            }
        }
    }

    fn wait_transfer_complete(&mut self) -> Result {
        loop {
            let last_block_count = self.registers().read(BLOCK_COUNT);
            if self.wait_transfer_interval()? {
                return Ok(());
            }
            if self.registers().read(BLOCK_COUNT) == last_block_count {
                return Err(self.abort(sdmmc::TRANSFER_COMPLETE_SOFTWARE_TIMEOUT));
            }
        }
    }

    /// Returns true if the transfer is complete and false after the time for
    /// one check of its progress.
    fn wait_transfer_interval(&mut self) -> Result<bool> {
        let waited = (NORMAL_INTERRUPT_STATUS_TRANSFER_COMPLETE.value(true)
            | NORMAL_INTERRUPT_STATUS_DMA_INTERRUPT.value(true))
        .bits() as u16;

        let mut timeout = Timeout::new(&self.environment, self.check_transfer_interval_ms);
        loop {
            let status = if let Some(interrupt) = self.environment.interrupt() {
                self.read_back();
                match interrupt.wait(self.check_transfer_interval_ms) {
                    Wakeup::Interrupt => {
                        let status = self.check_and_clear_interrupt_status(waited);
                        self.clear_interrupt();
                        status.map_err(|error| self.abort(error))?
                    }
                    // The abort stops accesses to the buffer.
                    Wakeup::Removed => return Err(self.abort(sdmmc::DEVICE_REMOVED)),
                    Wakeup::Timeout => return Ok(false),
                }
            } else {
                match self.check_and_clear_interrupt_status(waited) {
                    Ok(status) => status,
                    Err(sdmmc::NO_WAITED_INTERRUPT) => {
                        if !timeout.update(&self.environment) {
                            return Ok(false);
                        }
                        continue;
                    }
                    Err(error) => return Err(self.abort(error)),
                }
            };

            if NORMAL_INTERRUPT_STATUS_TRANSFER_COMPLETE.get(status) {
                return Ok(true);
            }
            self.write_dma_address(self.next_dma_address);
            self.next_dma_address += SDMA_BUFFER_BOUNDARY;
        }
    }

    fn read_response(&self, response: ResponseType) -> Response {
        let registers = self.registers();
        match response {
            ResponseType::R0 => Response::default(),
            ResponseType::R2 => {
                Response([RESPONSE0, RESPONSE1, RESPONSE2, RESPONSE3].map(|r| registers.read(r)))
            }
            _ => Response([registers.read(RESPONSE0), 0, 0, 0]),
        }
    }

    fn issue_with_device_clock(
        &mut self,
        command: &Command,
        mut transfer: Option<Transfer<'_>>,
    ) -> Result<Completion> {
        let mut completion = Completion::default();
        let needs_data_lines = transfer.is_some() || command.is_busy;
        self.wait_until_ready(needs_data_lines)?;

        let mut size = 0;
        if let Some(transfer) = &mut transfer {
            assert!(transfer.block_count() != 0);
            let block_count = transfer.block_count().min(MAX_BLOCK_COUNT.into()) as u16;
            completion.block_count = block_count.into();
            size = transfer.block_size * usize::from(block_count);

            self.environment.flush(&transfer.buffer.as_slice()[..size]);
            self.set_transfer(transfer, block_count);
        }
        compiler_fence(Ordering::SeqCst);

        self.enable_interrupt_status();
        self.set_command(command, transfer.is_some());
        let result = self.wait_command_complete().and_then(|()| {
            completion.response = self.read_response(command.response);
            if transfer.is_some() {
                self.wait_transfer_complete()?;
            }
            Ok(())
        });
        self.disable_interrupt_status();
        compiler_fence(Ordering::SeqCst);
        result?;

        if let Some(transfer) = transfer {
            if let crate::Buffer::FromDevice(buffer) = transfer.buffer {
                self.environment.invalidate(&mut buffer[..size]);
            }
            completion.stop_response = self.registers().read(RESPONSE3);
        }

        if needs_data_lines {
            self.wait_while_busy()?;
        }
        Ok(completion)
    }

    fn issue_stop_with_device_clock(&mut self) -> Result<u32> {
        self.wait_until_ready(false)?;

        self.enable_interrupt_status();
        self.set_command(&Command::with_busy(index::STOP_TRANSMISSION, 0), false);
        let result = self.wait_command_complete();
        self.disable_interrupt_status();
        result?;

        let response = self.read_response(ResponseType::R1);
        self.wait_while_busy()?;
        Ok(response.short())
    }

    /// Runs `issue` with a running clock on the bus.
    ///
    /// # Panics
    ///
    /// Panics if the clock of the device is disabled.
    fn with_bus_clock<T>(&mut self, issue: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        assert!(self.is_device_clock_enabled);

        let was_stopped = !self.is_bus_clock_running();
        if was_stopped {
            self.set_bus_clock(true);
            self.read_back();
            self.wait_clocks(COMMAND_GAP_CLOCKS);
        }

        let result = issue(self);

        self.wait_clocks(COMMAND_GAP_CLOCKS);
        if was_stopped {
            self.set_bus_clock(false);
        }
        result
    }

    pub(super) fn issue(
        &mut self,
        command: &Command,
        transfer: Option<Transfer<'_>>,
    ) -> Result<Completion> {
        self.with_bus_clock(|this| this.issue_with_device_clock(command, transfer))
    }

    pub(super) fn issue_stop(&mut self) -> Result<u32> {
        self.with_bus_clock(Self::issue_stop_with_device_clock)
    }
}

/// The interrupts that are used for commands.
#[doc(alias = "SD_HOST_STANDARD_NORMAL_INTERRUPT_ENABLE_ISSUE_COMMAND")]
fn normal_interrupts(value: Interrupt) -> ams_reg::FieldSet<Sdmmc> {
    NORMAL_INTERRUPT_COMMAND_COMPLETE.value(value)
        | NORMAL_INTERRUPT_TRANSFER_COMPLETE.value(value)
        | NORMAL_INTERRUPT_DMA_INTERRUPT.value(value)
}

#[doc(alias = "SD_HOST_STANDARD_ERROR_INTERRUPT_ENABLE_ISSUE_COMMAND")]
fn error_interrupts(value: Interrupt) -> ams_reg::FieldSet<Sdmmc> {
    ERROR_INTERRUPT_COMMAND_TIMEOUT_ERROR.value(value)
        | ERROR_INTERRUPT_COMMAND_CRC_ERROR.value(value)
        | ERROR_INTERRUPT_COMMAND_END_BIT_ERROR.value(value)
        | ERROR_INTERRUPT_COMMAND_INDEX_ERROR.value(value)
        | ERROR_INTERRUPT_DATA_TIMEOUT_ERROR.value(value)
        | ERROR_INTERRUPT_DATA_CRC_ERROR.value(value)
        | ERROR_INTERRUPT_DATA_END_BIT_ERROR.value(value)
        | ERROR_INTERRUPT_AUTO_CMD_ERROR.value(value)
}

/// Finds the most important error in the two error registers.
fn error_from_status(error: u16, auto_command_error: u16) -> Error {
    let errors = [
        (
            ERROR_INTERRUPT_STATUS_COMMAND_INDEX,
            sdmmc::RESPONSE_INDEX_ERROR,
        ),
        (
            ERROR_INTERRUPT_STATUS_COMMAND_END_BIT,
            sdmmc::RESPONSE_END_BIT_ERROR,
        ),
        (
            ERROR_INTERRUPT_STATUS_COMMAND_CRC,
            sdmmc::RESPONSE_CRC_ERROR,
        ),
        (
            ERROR_INTERRUPT_STATUS_COMMAND_TIMEOUT,
            sdmmc::RESPONSE_TIMEOUT_ERROR,
        ),
        (
            ERROR_INTERRUPT_STATUS_DATA_END_BIT,
            sdmmc::DATA_END_BIT_ERROR,
        ),
        (ERROR_INTERRUPT_STATUS_DATA_CRC, sdmmc::DATA_CRC_ERROR),
        (
            ERROR_INTERRUPT_STATUS_DATA_TIMEOUT,
            sdmmc::DATA_TIMEOUT_ERROR,
        ),
    ];
    if let Some((_, result)) = errors.into_iter().find(|(field, _)| field.get(error)) {
        return result;
    }
    if !ERROR_INTERRUPT_STATUS_AUTO_CMD.get(error) {
        return sdmmc::SD_HOST_STANDARD_UNKNOWN_ERROR;
    }

    let errors = [
        (
            AUTO_CMD_ERROR_AUTO_CMD_INDEX,
            sdmmc::AUTO_COMMAND_RESPONSE_INDEX_ERROR,
        ),
        (
            AUTO_CMD_ERROR_AUTO_CMD_END_BIT,
            sdmmc::AUTO_COMMAND_RESPONSE_END_BIT_ERROR,
        ),
        (
            AUTO_CMD_ERROR_AUTO_CMD_CRC,
            sdmmc::AUTO_COMMAND_RESPONSE_CRC_ERROR,
        ),
        (
            AUTO_CMD_ERROR_AUTO_CMD_TIMEOUT,
            sdmmc::AUTO_COMMAND_RESPONSE_TIMEOUT_ERROR,
        ),
    ];
    errors
        .into_iter()
        .find(|(field, _)| field.get(auto_command_error))
        .map_or(
            sdmmc::SD_HOST_STANDARD_UNKNOWN_AUTO_CMD_ERROR,
            |(_, result)| result,
        )
}
