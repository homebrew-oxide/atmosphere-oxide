// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_os::thread::sleep;
use ams_os::{InterruptEvent, expect_success, system_tick, tick_to_time_span};
use ams_pcv::{Clock, ClockControl};
use ams_reg::{FieldSet, Register, Registers};
use ams_results::{Result, i2c};
use ams_tegra::i2c::*;
use ams_tegra::{Flag, Switch};
use ams_util::TimeSpan;

use super::buses::BusInfo;
use crate::{SpeedMode, TransactionOption};

/// How long the controller may need for what fits its FIFO.
const TIMEOUT: TimeSpan = TimeSpan::from_millis(100);

/// The PLL that all controllers use, in Hz.
const SOURCE_CLOCK: u32 = 408_000_000;

const FIFO_TRIGGERS: FieldSet<I2c> = FIFO_CONTROL_RX_FIFO_TRIG
    .raw_value(7)
    .or(FIFO_CONTROL_TX_FIFO_TRIG.raw_value(7));

struct ClockSettings {
    high: u32,
    low: u32,
    divisor: u32,
    debounce: I2cCnfgDebounceCnt,
    /// The divisor of the source clock, minus one.
    source_divisor: u32,
}

/// The controller of an open bus, while no other thread uses it.
pub struct Controller<'a, R, P> {
    pub info: &'static BusInfo,
    pub registers: &'a R,
    pub interrupt: &'a InterruptEvent,
    pub power: &'a P,
}

impl<R: Registers<I2c>, P: ClockControl> Controller<'_, R, P> {
    /// Resets the controller and prepares it for packets.
    #[doc(alias = "ExecuteInitialConfig")]
    pub fn configure(&self) {
        self.reset();
        self.set_clock();
        self.enable_packet_mode();
        // Upstream ignores this as well. A transaction finds out if something is wrong.
        let _ = self.flush_fifos();
    }

    #[doc(alias = "ResetController")]
    fn reset(&self) {
        self.restart_clock(4);
    }

    /// The clock of the power bus is always on, because the regulators for the rest are on it.
    fn restart_clock(&self, source_divisor: u32) {
        if self.info.is_power_bus() {
            return;
        }
        let clock = expect_success(self.power.open_clock(self.info.device_code));
        clock.set_reset(true);
        clock.set_rate(SOURCE_CLOCK / (source_divisor + 1));
        clock.set_reset(false);
    }

    #[doc(alias = "SetClockRegisters")]
    fn set_clock(&self) {
        let standard = ClockSettings {
            high: 2,
            low: 4,
            divisor: 0x19,
            debounce: I2cCnfgDebounceCnt::Debounce4t,
            source_divisor: 0x13,
        };
        let is_power_bus = self.info.is_power_bus();
        let is_high_speed = !is_power_bus && self.info.speed_mode == SpeedMode::HighSpeed;
        let settings = match self.info.speed_mode {
            _ if is_power_bus => ClockSettings {
                divisor: 5,
                ..standard
            },
            SpeedMode::Standard => standard,
            SpeedMode::Fast => ClockSettings {
                source_divisor: 4,
                ..standard
            },
            SpeedMode::FastPlus => ClockSettings {
                divisor: 0x10,
                debounce: I2cCnfgDebounceCnt::NoDebounce,
                source_divisor: 2,
                ..standard
            },
            SpeedMode::HighSpeed => ClockSettings {
                high: 3,
                low: 8,
                divisor: 2,
                debounce: I2cCnfgDebounceCnt::NoDebounce,
                source_divisor: 2,
            },
        };

        let (timing_register, timing, divisor) = if is_high_speed {
            (
                HIGH_SPEED_TIMING_0,
                HS_INTERFACE_TIMING_0_HS_THIGH.value(settings.high)
                    | HS_INTERFACE_TIMING_0_HS_TLOW.value(settings.low),
                CLK_DIVISOR_REGISTER_HSMODE.value(settings.divisor),
            )
        } else {
            (
                INTERFACE_TIMING_0,
                INTERFACE_TIMING_0_THIGH.value(settings.high)
                    | INTERFACE_TIMING_0_TLOW.value(settings.low),
                CLK_DIVISOR_REGISTER_STD_FAST_MODE.value(settings.divisor),
            )
        };
        let registers = self.registers;
        registers.write_fields(timing_register, timing);
        registers.write_fields(CLK_DIVISOR_REGISTER, divisor);
        registers.write_fields(I2C_CNFG, I2C_CNFG_DEBOUNCE_CNT.value(settings.debounce));
        registers.read(I2C_CNFG);
        self.restart_clock(settings.source_divisor);
    }

    #[doc(alias = "SetPacketModeRegisters")]
    fn enable_packet_mode(&self) {
        let registers = self.registers;
        registers.modify(I2C_CNFG, I2C_CNFG_PACKET_MODE_EN.value(Start::Go));
        let load = CONFIG_LOAD_MSTR_CONFIG_LOAD.value(Switch::Enable);
        registers.modify(CONFIG_LOAD, load);
        registers.write_fields(FIFO_CONTROL, FIFO_TRIGGERS);
    }

    #[doc(alias = "FlushFifos")]
    fn flush_fifos(&self) -> Result {
        let flush = FIFO_CONTROL_FIFO_FLUSH.value(FifoControlFifoFlush::RxSetTxSet);
        self.registers
            .write_fields(FIFO_CONTROL, FIFO_TRIGGERS | flush);
        let is_done = FIFO_CONTROL_FIFO_FLUSH.value(FifoControlFifoFlush::RxUnsetTxUnset);
        for _ in 0..4 {
            if self.registers.has(FIFO_CONTROL, is_done) {
                return Ok(());
            }
            sleep(TimeSpan::from_millis(1));
        }
        match self.registers.has(FIFO_CONTROL, is_done) {
            true => Ok(()),
            false => Err(i2c::BUS_BUSY),
        }
    }

    /// Makes devices let go of a bus that they hold.
    #[doc(alias = "ClearBus")]
    fn clear_bus(&self) {
        let registers = self.registers;
        for _ in 0..3 {
            self.reset();

            let threshold = BUS_CLEAR_CONFIG_BC_SCLK_THRESHOLD.value(9);
            registers.write_fields(BUS_CLEAR_CONFIG, threshold);
            let stop = BUS_CLEAR_CONFIG_BC_STOP_COND.value(BusClearConfigBcStopCond::Stop);
            registers.modify(BUS_CLEAR_CONFIG, stop);
            let terminate =
                BUS_CLEAR_CONFIG_BC_TERMINATE.value(BusClearConfigBcTerminate::Immediate);
            registers.modify(BUS_CLEAR_CONFIG, terminate);

            let load = CONFIG_LOAD_MSTR_CONFIG_LOAD.value(Switch::Enable);
            registers.modify(CONFIG_LOAD, load);
            if !self.wait_while(CONFIG_LOAD, load) {
                continue;
            }

            let enable = BUS_CLEAR_CONFIG_BC_ENABLE.value(Switch::Enable);
            registers.modify(BUS_CLEAR_CONFIG, enable);
            if !self.wait_while(BUS_CLEAR_CONFIG, enable) {
                continue;
            }

            let not_cleared = BUS_CLEAR_STATUS_BC_STATUS.value(BusClearStatusBcStatus::NotCleared);
            if self.wait_while(BUS_CLEAR_STATUS, not_cleared) {
                break;
            }
        }
    }

    /// Waits about a millisecond for a register to change, and returns whether it did.
    fn wait_while(&self, register: Register<I2c>, fields: FieldSet<I2c>) -> bool {
        let start = system_tick();
        while self.registers.has(register, fields) {
            if tick_to_time_span(system_tick() - start).as_micros() > 1000 {
                return false;
            }
        }
        true
    }

    #[doc(alias = "Send")]
    pub fn send(&self, address: u8, data: &[u8], option: TransactionOption) -> Result {
        let registers = self.registers;
        let fifo_request = INTERRUPT_MASK_REGISTER_TFIFO_DATA_REQ_INT_EN.value(Switch::Enable);
        self.start(fifo_request, Direction::Write, address, data.len(), option);

        let mut words = data.chunks(size_of::<u32>());
        loop {
            let free = registers.get(FIFO_STATUS, FIFO_STATUS_TX_FIFO_EMPTY_CNT);
            for bytes in words.by_ref().take(free as usize) {
                let mut word = [0; size_of::<u32>()];
                word[..bytes.len()].copy_from_slice(bytes);
                registers.write(TX_PACKET_FIFO, u32::from_le_bytes(word));
            }
            if words.len() == 0 {
                break;
            }
            self.wait()?;
            self.check_errors()?;
        }

        registers.write_fields(INTERRUPT_MASK_REGISTER, common_interrupts());
        loop {
            self.check_errors()?;
            let is_complete = INTERRUPT_STATUS_REGISTER_PACKET_XFER_COMPLETE.value(Flag::Set);
            if registers.has(INTERRUPT_STATUS_REGISTER, is_complete) {
                break;
            }
            self.wait()?;
        }
        self.check_errors()?;
        self.disable_interrupts();
        Ok(())
    }

    #[doc(alias = "Receive")]
    pub fn receive(&self, address: u8, buffer: &mut [u8], option: TransactionOption) -> Result {
        let registers = self.registers;
        let fifo_request = INTERRUPT_MASK_REGISTER_RFIFO_DATA_REQ_INT_EN.value(Switch::Enable);
        self.start(fifo_request, Direction::Read, address, buffer.len(), option);

        let mut words = buffer.chunks_mut(size_of::<u32>());
        while words.len() > 0 {
            self.wait()?;
            self.check_errors()?;
            let full = registers.get(FIFO_STATUS, FIFO_STATUS_RX_FIFO_FULL_CNT);
            for bytes in words.by_ref().take(full as usize) {
                let word = registers.read(RX_FIFO).to_le_bytes();
                bytes.copy_from_slice(&word[..bytes.len()]);
            }
        }
        Ok(())
    }

    /// Enables the interrupts and sends the header of a packet.
    #[doc(alias = "WriteHeader")]
    fn start(
        &self,
        fifo_request: FieldSet<I2c>,
        direction: Direction,
        address: u8,
        size: usize,
        option: TransactionOption,
    ) {
        let registers = self.registers;
        registers.write_fields(INTERRUPT_MASK_REGISTER, fifo_request | common_interrupts());
        registers.write_fields(
            INTERRUPT_STATUS_REGISTER,
            INTERRUPT_STATUS_REGISTER_ARB_LOST.value(Flag::Set)
                | INTERRUPT_STATUS_REGISTER_NOACK.value(Flag::Set)
                | INTERRUPT_STATUS_REGISTER_RFIFO_UNF.value(Flag::Set)
                | INTERRUPT_STATUS_REGISTER_TFIFO_OVF.value(Flag::Set)
                | INTERRUPT_STATUS_REGISTER_PACKET_XFER_COMPLETE.value(Flag::Set)
                | INTERRUPT_STATUS_REGISTER_ALL_PACKETS_XFER_COMPLETE.value(Flag::Set),
        );
        // Upstream ignores this as well.
        let _ = self.flush_fifos();

        registers.write_fields(
            TX_PACKET_FIFO,
            IO_PACKET_HEADER_WORD0_PROT_HDR_SZ.value(ProtocolHeaderSize::OneWord)
                | IO_PACKET_HEADER_WORD0_PKT_ID.value(0)
                | IO_PACKET_HEADER_WORD0_CONTROLLER_ID.value(0)
                | IO_PACKET_HEADER_WORD0_PROTOCOL.value(PacketProtocol::I2c)
                | IO_PACKET_HEADER_WORD0_PKT_TYPE.value(PacketType::Request),
        );
        registers.write_fields(
            TX_PACKET_FIFO,
            IO_PACKET_HEADER_WORD1_PAYLOAD_SIZE.value(size as u32 - 1),
        );
        let high_speed = match self.info.speed_mode {
            SpeedMode::HighSpeed => Switch::Enable,
            _ => Switch::Disable,
        };
        let end = match option.contains(TransactionOption::STOP) {
            true => RepeatStartStop::StopCondition,
            false => RepeatStartStop::RepeatStartCondition,
        };
        // The lowest bit of the first byte on the bus is the direction.
        let address = u32::from(address & 0x7F) << 1 | direction as u32;
        registers.write_fields(
            TX_PACKET_FIFO,
            IO_PACKET_PROTOCOL_HEADER_HS_MODE.value(high_speed)
                | IO_PACKET_PROTOCOL_HEADER_CONTINUE_ON_NACK.value(Switch::Disable)
                | IO_PACKET_PROTOCOL_HEADER_SEND_START_BYTE.value(Switch::Disable)
                | IO_PACKET_PROTOCOL_HEADER_READ_WRITE.value(direction)
                | IO_PACKET_PROTOCOL_HEADER_ADDRESS_MODE.value(AddressMode::SevenBit)
                | IO_PACKET_PROTOCOL_HEADER_IE.value(Switch::Enable)
                | IO_PACKET_PROTOCOL_HEADER_REPEAT_START_STOP.value(end)
                | IO_PACKET_PROTOCOL_HEADER_CONTINUE_XFER
                    .value(ContinueTransfer::UseRepeatStartStop)
                | IO_PACKET_PROTOCOL_HEADER_HS_MASTER_ADDR.value(0)
                | IO_PACKET_PROTOCOL_HEADER_SLAVE_ADDR.value(address),
        );
    }

    /// Waits for an interrupt.
    fn wait(&self) -> Result {
        self.interrupt.clear();
        if self.interrupt.wait_timeout(TIMEOUT) {
            return Ok(());
        }
        self.recover();
        Err(i2c::TIMEOUT)
    }

    #[doc(alias = "CheckAndHandleError")]
    fn check_errors(&self) -> Result {
        self.transaction_result().inspect_err(|_| self.recover())
    }

    /// Prepares the controller for the next transaction after an error.
    #[doc(alias = "HandleTransactionError")]
    fn recover(&self) {
        self.configure();
        self.disable_interrupts();
        self.interrupt.clear();
    }

    #[doc(alias = "GetTransactionResult")]
    fn transaction_result(&self) -> Result {
        let packet = self.registers.read(PACKET_TRANSFER_STATUS);
        let interrupt = self.registers.read(INTERRUPT_STATUS_REGISTER);

        let is_set = |field: ams_reg::Field<I2c, Flag>, value| field.get(value) == Flag::Set;
        if is_set(PACKET_TRANSFER_STATUS_NOACK_FOR_DATA, packet)
            || is_set(PACKET_TRANSFER_STATUS_NOACK_FOR_ADDR, packet)
            || is_set(INTERRUPT_STATUS_REGISTER_NOACK, interrupt)
        {
            return Err(i2c::NO_ACK);
        }
        if is_set(PACKET_TRANSFER_STATUS_ARB_LOST, packet)
            || is_set(INTERRUPT_STATUS_REGISTER_ARB_LOST, interrupt)
        {
            self.clear_bus();
            return Err(i2c::BUS_BUSY);
        }
        Ok(())
    }

    #[doc(alias = "DisableInterruptMask")]
    fn disable_interrupts(&self) {
        self.registers.write(INTERRUPT_MASK_REGISTER, 0);
        self.registers.read(INTERRUPT_MASK_REGISTER);
    }
}

fn common_interrupts() -> FieldSet<I2c> {
    INTERRUPT_MASK_REGISTER_ARB_LOST_INT_EN.value(Switch::Enable)
        | INTERRUPT_MASK_REGISTER_NOACK_INT_EN.value(Switch::Enable)
        | INTERRUPT_MASK_REGISTER_PACKET_XFER_COMPLETE_INT_EN.value(Switch::Enable)
}
