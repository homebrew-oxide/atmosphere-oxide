// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_reg::RegisterValue;
use ams_results::Result;
use bitflags::bitflags;
use bytemuck::Pod;

use crate::CommandList;

bitflags! {
    /// What the controller does around the bytes of a transaction.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct TransactionOption: u32 {
        /// Every transaction begins with a start condition, even without this.
        #[doc(alias = "TransactionOption_StartCondition")]
        const START = 1 << 0;
        /// Without this the bus stays taken, and the next transaction repeats the start condition.
        #[doc(alias = "TransactionOption_StopCondition")]
        const STOP = 1 << 1;

        // Clients can send any bits.
        const _ = !0;
    }
}

/// The frequency of a bus in Hz.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum SpeedMode {
    Standard = 100_000,
    Fast = 400_000,
    FastPlus = 1_000_000,
    HighSpeed = 3_400_000,
}

/// An open device on a bus.
///
/// Buffers must not be empty.
#[doc(alias = "I2cSession")]
pub trait Device {
    #[doc(alias = "Send")]
    fn send(&self, data: &[u8], option: TransactionOption) -> Result;

    #[doc(alias = "Receive")]
    fn receive(&self, buffer: &mut [u8], option: TransactionOption) -> Result;

    /// Runs the commands of a [`CommandList`] without transactions of others in between. The
    /// received bytes of all commands are next to each other in `buffer`.
    #[doc(alias = "ExecuteCommandList")]
    fn execute_command_list(&self, buffer: &mut [u8], commands: &[u8]) -> Result;

    /// Sets how often a transaction is tried again if the device does not answer in time.
    #[doc(alias = "SetRetryPolicy")]
    fn set_retry_policy(&self, max_retry_count: i32, retry_interval_us: i32);

    /// Reads a register, which has the byte order of the console.
    #[doc(alias = "ReadSingleRegister")]
    fn read_register<T: RegisterValue + Pod>(&self, address: u8) -> Result<T> {
        let mut commands = CommandList::new();
        commands.send(TransactionOption::START, &[address])?;
        let option = TransactionOption::START | TransactionOption::STOP;
        commands.receive(option, size_of::<T>() as u8)?;
        let mut value = T::zeroed();
        self.execute_command_list(bytemuck::bytes_of_mut(&mut value), commands.as_bytes())?;
        Ok(value)
    }

    /// Writes a register, which has the byte order of the console.
    #[doc(alias = "WriteSingleRegister")]
    fn write_register<T: RegisterValue + Pod>(&self, address: u8, value: T) -> Result {
        let mut data = [0; 1 + size_of::<u64>()];
        let data = &mut data[..1 + size_of::<T>()];
        data[0] = address;
        data[1..].copy_from_slice(bytemuck::bytes_of(&value));
        self.send(data, TransactionOption::START | TransactionOption::STOP)
    }
}

impl<D: Device + ?Sized> Device for &D {
    fn send(&self, data: &[u8], option: TransactionOption) -> Result {
        (**self).send(data, option)
    }

    fn receive(&self, buffer: &mut [u8], option: TransactionOption) -> Result {
        (**self).receive(buffer, option)
    }

    fn execute_command_list(&self, buffer: &mut [u8], commands: &[u8]) -> Result {
        (**self).execute_command_list(buffer, commands)
    }

    fn set_retry_policy(&self, max_retry_count: i32, retry_interval_us: i32) {
        (**self).set_retry_policy(max_retry_count, retry_interval_us);
    }
}
