// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A chip with 256 registers of one or two bytes.

use std::cell::{Cell, RefCell};

use ams_i2c::{Device, TransactionOption};
use ams_results::{Result, i2c};

pub struct Chip {
    registers: RefCell<[u16; 256]>,
    writes: RefCell<Vec<(u8, u16)>>,
    accesses: Cell<u32>,
    /// Every access with a number that this divides fails.
    pub failing: Cell<Option<u32>>,
    /// The model of the fuel gauge is zero until it is unlocked.
    has_hidden_model: bool,
}

impl Chip {
    /// Fills the registers like the program that ran upstream's code.
    pub fn new(seed: u32, mask: u16, has_hidden_model: bool) -> Self {
        let value = |address: usize| {
            let product = (address as u32).wrapping_mul(0x9E37_79B1);
            (product.wrapping_mul(seed) >> 7) as u16 & mask
        };
        Self {
            registers: RefCell::new(std::array::from_fn(value)),
            writes: RefCell::default(),
            accesses: Cell::new(0),
            failing: Cell::new(None),
            has_hidden_model,
        }
    }

    pub fn preset(&self, address: u8, value: u16) {
        self.registers.borrow_mut()[usize::from(address)] = value;
    }

    pub fn take_writes(&self) -> Vec<(u8, u16)> {
        self.writes.take()
    }

    fn access(&self) -> Result {
        self.accesses.set(self.accesses.get() + 1);
        match self.failing.get() {
            Some(every) if self.accesses.get().is_multiple_of(every) => Err(i2c::NO_ACK),
            _ => Ok(()),
        }
    }
}

impl Device for Chip {
    fn send(&self, data: &[u8], _option: TransactionOption) -> Result {
        self.access()?;
        let (address, value) = match *data {
            [address, value] => (address, u16::from(value)),
            [address, low, high] => (address, u16::from_le_bytes([low, high])),
            _ => unreachable!(),
        };
        self.preset(address, value);
        self.writes.borrow_mut().push((address, value));
        Ok(())
    }

    fn receive(&self, _buffer: &mut [u8], _option: TransactionOption) -> Result {
        unreachable!()
    }

    fn execute_command_list(&self, buffer: &mut [u8], commands: &[u8]) -> Result {
        self.access()?;
        // Sending one byte is the first command: what to do, how many bytes, the address.
        let address = commands[2];
        let registers = self.registers.borrow();
        let is_locked = [registers[0x62], registers[0x63]] != [0x59, 0xC4];
        let is_hidden = self.has_hidden_model && is_locked && (0x80..0xB0).contains(&address);
        let value = if is_hidden {
            0
        } else {
            registers[usize::from(address)]
        };
        buffer.copy_from_slice(&value.to_le_bytes()[..buffer.len()]);
        Ok(())
    }

    fn set_retry_policy(&self, _max_retry_count: i32, _retry_interval_us: i32) {
        unreachable!()
    }
}
