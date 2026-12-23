// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Short transfers on an I2C bus.

use core::fmt;

use ams_reg::Registers;
use ams_tegra::i2c::{
    self as regs, BusClearConfigBcStopCond, BusClearConfigBcTerminate, Direction,
    I2cCnfgDebounceCnt, I2cStatusBusy, I2cStatusCmd1Stat, Start,
};
use ams_tegra::{Flag, Switch};
use ams_util::Timer;

/// The controller sends up to this many bytes without the FIFO.
const MAX_TRANSFER_SIZE: usize = 4;

/// The transfer is too long or the device did not acknowledge it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransferError;

impl fmt::Display for TransferError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("I2C transfer failed")
    }
}

impl core::error::Error for TransferError {}

/// Access to the registers of the devices on a bus.
pub trait I2cBus {
    /// Reads up to four bytes, starting at a register of a device.
    #[doc(alias = "Query")]
    fn query(&self, device: u8, register: u8, output: &mut [u8]) -> Result<(), TransferError>;

    /// Writes up to three bytes, starting at a register of a device.
    #[doc(alias = "Send")]
    fn send(&self, device: u8, register: u8, data: &[u8]) -> Result<(), TransferError>;

    /// Reads one register. This is zero if the device does not answer.
    #[doc(alias = "QueryByte")]
    fn query_byte(&self, device: u8, register: u8) -> u8 {
        let mut value = [0];
        match self.query(device, register, &mut value) {
            Ok(()) => value[0],
            Err(TransferError) => 0,
        }
    }

    #[doc(alias = "SendByte")]
    fn send_byte(&self, device: u8, register: u8, value: u8) -> Result<(), TransferError> {
        self.send(device, register, &[value])
    }
}

impl<I: I2cBus + ?Sized> I2cBus for &I {
    fn query(&self, device: u8, register: u8, output: &mut [u8]) -> Result<(), TransferError> {
        (**self).query(device, register, output)
    }

    fn send(&self, device: u8, register: u8, data: &[u8]) -> Result<(), TransferError> {
        (**self).send(device, register, data)
    }
}

/// One I2C controller.
#[derive(Debug)]
#[doc(alias = "i2c")]
pub struct I2cController<R, T> {
    registers: R,
    timer: T,
}

impl<R: Registers<regs::I2c>, T: Timer> I2cController<R, T> {
    pub const fn new(registers: R, timer: T) -> Self {
        Self { registers, timer }
    }

    #[doc(alias = "Initialize")]
    pub fn initialize(&self) {
        const DIVISOR: u32 = 19200u32.div_ceil(8 * 400);
        self.registers.write_fields(
            regs::CLK_DIVISOR_REGISTER,
            regs::CLK_DIVISOR_REGISTER_STD_FAST_MODE.value(DIVISOR - 1)
                | regs::CLK_DIVISOR_REGISTER_HSMODE.value(1),
        );
        self.clear_bus();
        let status = self.registers.read(regs::INTERRUPT_STATUS_REGISTER);
        self.registers
            .write(regs::INTERRUPT_STATUS_REGISTER, status);
    }

    fn clear_bus(&self) {
        self.registers.write_fields(
            regs::BUS_CLEAR_CONFIG,
            regs::BUS_CLEAR_CONFIG_BC_SCLK_THRESHOLD.value(9)
                | regs::BUS_CLEAR_CONFIG_BC_STOP_COND.value(BusClearConfigBcStopCond::NoStop)
                | regs::BUS_CLEAR_CONFIG_BC_TERMINATE.value(BusClearConfigBcTerminate::Immediate)
                | regs::BUS_CLEAR_CONFIG_BC_ENABLE.value(Switch::Enable),
        );
        self.load_config();

        let done = regs::INTERRUPT_STATUS_REGISTER_BUS_CLEAR_DONE.value(Flag::Set);
        for _ in 0..10 {
            if self.registers.has(regs::INTERRUPT_STATUS_REGISTER, done) {
                break;
            }
            self.timer.wait_us(25);
        }
        self.registers.read(regs::BUS_CLEAR_STATUS);
    }

    fn load_config(&self) {
        // Nintendo sets bit 5, which has no documented meaning.
        self.registers.write_fields(
            regs::CONFIG_LOAD,
            regs::CONFIG_LOAD_RESERVED_BIT_5.value(1)
                | regs::CONFIG_LOAD_TIMEOUT_CONFIG_LOAD.value(Switch::Enable)
                | regs::CONFIG_LOAD_MSTR_CONFIG_LOAD.value(Switch::Enable),
        );
        let loaded = regs::CONFIG_LOAD_MSTR_CONFIG_LOAD.value(Switch::Disable);
        for _ in 0..20 {
            if self.registers.has(regs::CONFIG_LOAD, loaded) {
                return;
            }
            self.timer.wait_us(1);
        }
    }

    fn transfer(&self, direction: Direction, size: usize) -> Result<(), TransferError> {
        self.registers.write_fields(
            regs::I2C_CNFG,
            regs::I2C_CNFG_DEBOUNCE_CNT.value(I2cCnfgDebounceCnt::Debounce4t)
                | regs::I2C_CNFG_NEW_MASTER_FSM.value(Switch::Enable)
                | regs::I2C_CNFG_CMD1.value(direction)
                | regs::I2C_CNFG_LENGTH.value(size as u32 - 1),
        );
        self.load_config();
        self.registers
            .modify(regs::I2C_CNFG, regs::I2C_CNFG_SEND.value(Start::Go));

        let idle = regs::I2C_STATUS_BUSY.value(I2cStatusBusy::NotBusy);
        while !self.registers.has(regs::I2C_STATUS, idle) {}
        match self
            .registers
            .get(regs::I2C_STATUS, regs::I2C_STATUS_CMD1_STAT)
        {
            I2cStatusCmd1Stat::Sl1XferSuccessful => Ok(()),
            _ => Err(TransferError),
        }
    }

    fn set_address(&self, device: u8, direction: Direction) {
        self.registers.write_fields(
            regs::I2C_CMD_ADDR0,
            regs::I2C_CMD_ADDR0_7BIT_ADDR.value(device.into())
                | regs::I2C_CMD_ADDR0_7BIT_RW.value(direction),
        );
    }

    /// `data` must have 1 to 4 bytes.
    fn write(&self, device: u8, data: &[u8]) -> Result<(), TransferError> {
        let mut word = [0; MAX_TRANSFER_SIZE];
        word[..data.len()].copy_from_slice(data);
        self.set_address(device, Direction::Write);
        self.registers
            .write(regs::I2C_CMD_DATA1, u32::from_le_bytes(word));
        self.transfer(Direction::Write, data.len())
    }
}

impl<R: Registers<regs::I2c>, T: Timer> I2cBus for I2cController<R, T> {
    fn query(&self, device: u8, register: u8, output: &mut [u8]) -> Result<(), TransferError> {
        let size = output.len();
        self.write(device, &[register])?;
        if size == 0 || size > MAX_TRANSFER_SIZE {
            return Err(TransferError);
        }
        self.set_address(device, Direction::Read);
        self.transfer(Direction::Read, size)?;
        let word = self.registers.read(regs::I2C_CMD_DATA1).to_le_bytes();
        output.copy_from_slice(&word[..size]);
        Ok(())
    }

    fn send(&self, device: u8, register: u8, data: &[u8]) -> Result<(), TransferError> {
        let mut buffer = [0; MAX_TRANSFER_SIZE];
        buffer[0] = register;
        buffer
            .get_mut(1..data.len() + 1)
            .ok_or(TransferError)?
            .copy_from_slice(data);
        self.write(device, &buffer[..data.len() + 1])
    }
}

#[cfg(test)]
pub(crate) mod fake {
    use std::boxed::Box;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::vec::Vec;

    use super::*;

    /// Devices with 256 registers of one byte each.
    #[derive(Default)]
    pub struct FakeBus {
        pub values: RefCell<HashMap<(u8, u8), u8>>,
        pub writes: RefCell<Vec<(u8, u8, u8)>>,
        pub broken: Option<Box<dyn Fn(u8) -> bool>>,
    }

    impl FakeBus {
        pub fn with(values: &[((u8, u8), u8)]) -> Self {
            Self {
                values: RefCell::new(values.iter().copied().collect()),
                ..Self::default()
            }
        }
    }

    impl I2cBus for FakeBus {
        fn query(&self, device: u8, register: u8, output: &mut [u8]) -> Result<(), TransferError> {
            if self.broken.as_ref().is_some_and(|broken| broken(device)) {
                return Err(TransferError);
            }
            let values = self.values.borrow();
            for (register, output) in (register..).zip(output) {
                *output = values.get(&(device, register)).copied().unwrap_or(0);
            }
            Ok(())
        }

        fn send(&self, device: u8, register: u8, data: &[u8]) -> Result<(), TransferError> {
            for (register, value) in (register..).zip(data) {
                self.writes.borrow_mut().push((device, register, *value));
                self.values.borrow_mut().insert((device, register), *value);
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use ams_exo_mock::Bus;

    use super::*;

    fn controller() -> (
        Bus,
        ams_exo_mock::Block<regs::I2c>,
        I2cController<ams_exo_mock::Block<regs::I2c>, ams_exo_mock::Clock>,
    ) {
        let bus = Bus::new();
        let registers = bus.block("i2c");
        // The controller clears the bits after it has loaded the settings.
        registers.on_write(regs::CONFIG_LOAD, |_| 0);
        let controller = I2cController::new(registers.clone(), bus.timer());
        (bus, registers, controller)
    }

    #[test]
    fn initializes() {
        let (bus, registers, i2c) = controller();
        registers.preset(regs::INTERRUPT_STATUS_REGISTER, 0x800);
        i2c.initialize();
        assert_eq!(
            bus.take_writes(),
            [
                ("i2c", 0x6C, 0x0005_0001),
                ("i2c", 0x84, 0x0009_0003),
                ("i2c", 0x8C, 0x25),
                ("i2c", 0x68, 0x800)
            ]
        );
    }

    #[test]
    fn writes_registers() {
        let (bus, _, i2c) = controller();
        i2c.send(0x3C, 0x41, &[0x58]).unwrap();
        assert_eq!(
            bus.take_writes(),
            [
                ("i2c", 0x04, 0x78),
                ("i2c", 0x0C, 0x5841),
                ("i2c", 0x00, 0x2802),
                ("i2c", 0x8C, 0x25),
                ("i2c", 0x00, 0x2A02)
            ]
        );
        assert_eq!(i2c.send(0x3C, 0x41, &[0; 4]), Err(TransferError));
        assert!(bus.take_writes().is_empty());
    }

    #[test]
    fn reads_registers() {
        let (bus, registers, i2c) = controller();
        registers.script(regs::I2C_CMD_DATA1, [0x1234_5678]);
        let mut data = [0; 3];
        i2c.query(0x68, 0x07, &mut data).unwrap();
        assert_eq!(data, [0x78, 0x56, 0x34]);
        let writes = bus.take_writes();
        assert_eq!(writes[5], ("i2c", 0x04, 0xD1));
        assert_eq!(writes[6], ("i2c", 0x00, 0x2844));
        assert_eq!(i2c.query(0x68, 0x07, &mut [0; 5]), Err(TransferError));
    }

    #[test]
    fn reports_missing_devices() {
        let (_, registers, i2c) = controller();
        registers.preset(regs::I2C_STATUS, 1);
        assert_eq!(i2c.send_byte(1, 2, 3), Err(TransferError));
        assert_eq!(i2c.query_byte(1, 2), 0);
    }
}
