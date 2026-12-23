// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Commands for the device and their transfers.

use core::ops::Range;

/// Numbers of the commands of the SD and eMMC standards.
///
/// Some numbers mean different things for SD cards and eMMC.
#[doc(alias = "CommandIndex")]
pub mod index {
    pub const GO_IDLE_STATE: u8 = 0;
    pub const SEND_OP_COND: u8 = 1;
    pub const ALL_SEND_CID: u8 = 2;
    pub const SEND_RELATIVE_ADDR: u8 = 3;
    pub const SET_RELATIVE_ADDR: u8 = 3;
    pub const SET_DSR: u8 = 4;
    pub const SWITCH: u8 = 6;
    pub const SELECT_CARD: u8 = 7;
    pub const DESELECT_CARD: u8 = 7;
    pub const SEND_IF_COND: u8 = 8;
    pub const SEND_EXT_CSD: u8 = 8;
    pub const SEND_CSD: u8 = 9;
    pub const SEND_CID: u8 = 10;
    pub const VOLTAGE_SWITCH: u8 = 11;
    pub const STOP_TRANSMISSION: u8 = 12;
    pub const SEND_STATUS: u8 = 13;
    pub const SEND_TASK_STATUS: u8 = 13;
    pub const GO_INACTIVE_STATE: u8 = 15;
    pub const SET_BLOCK_LEN: u8 = 16;
    pub const READ_SINGLE_BLOCK: u8 = 17;
    pub const READ_MULTIPLE_BLOCK: u8 = 18;
    /// The tuning command of SD cards.
    pub const SEND_TUNING_BLOCK: u8 = 19;
    pub const SPEED_CLASS_CONTROL: u8 = 20;
    /// The tuning command of eMMC and of the game card controller.
    pub const SEND_TUNING_BLOCK_HS200: u8 = 21;
    pub const ADDRESS_EXTENSION: u8 = 22;
    pub const SET_BLOCK_COUNT: u8 = 23;
    pub const WRITE_BLOCK: u8 = 24;
    pub const WRITE_MULTIPLE_BLOCK: u8 = 25;
    pub const PROGRAM_CSD: u8 = 27;
    pub const SET_WRITE_PROT: u8 = 28;
    pub const CLEAR_WRITE_PROT: u8 = 29;
    pub const SEND_WRITE_PROT: u8 = 30;
    pub const ERASE_WRITE_BLOCK_START: u8 = 32;
    pub const ERASE_WRITE_BLOCK_END: u8 = 33;
    pub const ERASE_GROUP_START: u8 = 35;
    pub const ERASE_GROUP_END: u8 = 36;
    pub const ERASE: u8 = 38;
    pub const LOCK_UNLOCK: u8 = 42;
    pub const APP_CMD: u8 = 55;
    pub const GEN_CMD: u8 = 56;

    pub const GC_ASIC_WRITE_OPERATION: u8 = 60;
    pub const GC_ASIC_FINISH_OPERATION: u8 = 61;
    pub const GC_ASIC_SLEEP: u8 = 62;
    pub const GC_ASIC_UPDATE_KEY: u8 = 63;
}

/// Numbers of the SD commands that follow [`index::APP_CMD`].
#[doc(alias = "SdCardApplicationCommandIndex")]
pub mod application_index {
    pub const SET_BUS_WIDTH: u8 = 6;
    pub const SD_STATUS: u8 = 13;
    pub const SEND_NUM_WRITE_BLOCKS: u8 = 22;
    pub const SET_WRITE_BLOCK_ERASE_COUNT: u8 = 23;
    pub const SD_SEND_OP_COND: u8 = 41;
    pub const SET_CLEAR_CARD_DETECT: u8 = 42;
    pub const SEND_SCR: u8 = 51;
}

/// The format of the answer to a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResponseType {
    /// No answer.
    R0 = 0,
    /// The device status.
    R1 = 1,
    /// 128 bits, the CID or the CSD.
    R2 = 2,
    /// The operating conditions.
    R3 = 3,
    /// The relative address.
    R6 = 4,
    /// The interface condition.
    R7 = 5,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Command {
    pub index: u8,
    pub argument: u32,
    pub response: ResponseType,
    /// Whether the device signals busy after the answer.
    pub is_busy: bool,
}

impl Command {
    pub const fn new(index: u8, argument: u32, response: ResponseType) -> Self {
        Self {
            index,
            argument,
            response,
            is_busy: false,
        }
    }

    /// Creates a command with an [`ResponseType::R1`] answer after which the
    /// device can be busy.
    pub const fn with_busy(index: u8, argument: u32) -> Self {
        Self {
            index,
            argument,
            response: ResponseType::R1,
            is_busy: true,
        }
    }
}

/// The answer to a command.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Response(pub [u32; 4]);

impl Response {
    /// Returns the answer to all commands except those with
    /// [`ResponseType::R2`].
    pub const fn short(self) -> u32 {
        self.0[0]
    }

    /// Returns the answer for [`ResponseType::R2`], least significant byte
    /// first and without the checksum.
    pub fn long(self) -> [u8; 16] {
        let mut bytes = [0; 16];
        for (bytes, word) in bytes.as_chunks_mut().0.iter_mut().zip(self.0) {
            *bytes = word.to_le_bytes();
        }
        bytes
    }
}

/// The memory of a transfer and its direction.
#[derive(Debug)]
pub enum Buffer<'a> {
    #[doc(alias = "TransferDirection_ReadFromDevice")]
    FromDevice(&'a mut [u8]),
    #[doc(alias = "TransferDirection_WriteToDevice")]
    ToDevice(&'a [u8]),
}

impl Buffer<'_> {
    pub const fn is_read(&self) -> bool {
        matches!(self, Self::FromDevice(_))
    }

    /// Returns part of the buffer.
    pub fn slice(&mut self, range: Range<usize>) -> Buffer<'_> {
        match self {
            Self::FromDevice(buffer) => Buffer::FromDevice(&mut buffer[range]),
            Self::ToDevice(buffer) => Buffer::ToDevice(&buffer[range]),
        }
    }

    pub fn as_slice(&self) -> &[u8] {
        match self {
            Self::FromDevice(buffer) => buffer,
            Self::ToDevice(buffer) => buffer,
        }
    }

    /// Returns the address that a device can use to access the buffer.
    pub(crate) fn expose_address(&mut self) -> usize {
        match self {
            Self::FromDevice(buffer) => buffer.as_mut_ptr().expose_provenance(),
            Self::ToDevice(buffer) => buffer.as_ptr().expose_provenance(),
        }
    }
}

/// The data that comes with a command.
#[derive(Debug)]
#[doc(alias = "TransferData")]
pub struct Transfer<'a> {
    pub(crate) buffer: Buffer<'a>,
    pub(crate) block_size: usize,
    pub(crate) is_multi_block: bool,
}

impl<'a> Transfer<'a> {
    /// Transfers the whole buffer as one block.
    pub const fn single(buffer: Buffer<'a>) -> Self {
        let block_size = match &buffer {
            Buffer::FromDevice(buffer) => buffer.len(),
            Buffer::ToDevice(buffer) => buffer.len(),
        };
        Self {
            buffer,
            block_size,
            is_multi_block: false,
        }
    }

    /// Transfers many blocks and lets the controller send
    /// [`index::STOP_TRANSMISSION`] after the last one.
    ///
    /// # Panics
    ///
    /// Panics if the buffer does not consist of whole blocks.
    pub fn blocks(buffer: Buffer<'a>, block_size: usize) -> Self {
        assert!(buffer.as_slice().len().is_multiple_of(block_size));
        Self {
            buffer,
            block_size,
            is_multi_block: true,
        }
    }

    pub const fn buffer(&mut self) -> &mut Buffer<'a> {
        &mut self.buffer
    }

    pub const fn block_size(&self) -> usize {
        self.block_size
    }

    pub fn block_count(&self) -> usize {
        self.buffer.as_slice().len() / self.block_size
    }

    pub const fn is_multi_block(&self) -> bool {
        self.is_multi_block
    }
}

/// What a finished command returned.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Completion {
    pub response: Response,
    /// The number of transferred blocks, which can be less than requested.
    pub block_count: u32,
    /// The answer to the [`index::STOP_TRANSMISSION`] command that the
    /// controller sent after the transfer.
    pub stop_response: u32,
}
