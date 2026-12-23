// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use ams_results::{Result, i2c, sf};

use crate::TransactionOption;

const SEND: u8 = 0;
const RECEIVE: u8 = 1;
const EXTENSION: u8 = 2;

/// The bits of the first byte with one of the numbers above.
const COMMAND_MASK: u8 = 0x3;
/// The bits of the first byte with the kind of an extension. The only one is to sleep.
const EXTENSION_SHIFT: u32 = 2;
const EXTENSION_SLEEP: u8 = 0;
const START: u8 = 1 << 6;
const STOP: u8 = 1 << 7;

/// Transactions that run together. See
/// [`Device::execute_command_list`](crate::Device::execute_command_list).
#[derive(Clone)]
#[doc(alias = "CommandListFormatter")]
pub struct CommandList {
    bytes: [u8; Self::MAX_SIZE],
    size: usize,
}

impl CommandList {
    #[doc(alias = "CommandListLengthMax")]
    pub const MAX_SIZE: usize = 0x100;

    pub const fn new() -> Self {
        Self {
            bytes: [0; Self::MAX_SIZE],
            size: 0,
        }
    }

    #[doc(alias = "GetCurrentLength")]
    #[doc(alias = "GetCurrentCommandList")]
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.size]
    }

    /// Fails with [`COMMAND_LIST_FULL`](i2c::COMMAND_LIST_FULL) if there is no more room, as the
    /// other functions do.
    #[doc(alias = "EnqueueSendCommand")]
    pub fn send(&mut self, option: TransactionOption, data: &[u8]) -> Result {
        // The size fits because the whole list is not larger.
        self.add([SEND | flags(option), data.len() as u8], data)
    }

    #[doc(alias = "EnqueueReceiveCommand")]
    pub fn receive(&mut self, option: TransactionOption, size: u8) -> Result {
        self.add([RECEIVE | flags(option), size], &[])
    }

    #[doc(alias = "EnqueueSleepCommand")]
    pub fn sleep(&mut self, microseconds: u8) -> Result {
        let header = EXTENSION | EXTENSION_SLEEP << EXTENSION_SHIFT;
        self.add([header, microseconds], &[])
    }

    fn add(&mut self, header: [u8; 2], data: &[u8]) -> Result {
        let rest = &mut self.bytes[self.size..];
        let size = header.len() + data.len();
        let target = rest.get_mut(..size).ok_or(i2c::COMMAND_LIST_FULL)?;
        target[..2].copy_from_slice(&header);
        target[2..].copy_from_slice(data);
        self.size += size;
        Ok(())
    }
}

impl Default for CommandList {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for CommandList {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(commands(self.as_bytes())).finish()
    }
}

fn flags(option: TransactionOption) -> u8 {
    let mut flags = 0;
    if option.contains(TransactionOption::START) {
        flags |= START;
    }
    if option.contains(TransactionOption::STOP) {
        flags |= STOP;
    }
    flags
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Command<'a> {
    Send(TransactionOption, &'a [u8]),
    Receive(TransactionOption, usize),
    Sleep(u8),
}

/// Reads the commands in a list. Ends after the first one that is damaged, which is an error.
pub(crate) fn commands(mut bytes: &[u8]) -> impl Iterator<Item = Result<Command<'_>>> {
    core::iter::from_fn(move || {
        if bytes.is_empty() {
            return None;
        }
        let command = split_command(&mut bytes);
        if command.is_none() {
            bytes = &[];
        }
        Some(command.ok_or(sf::PRECONDITION_VIOLATION))
    })
}

fn split_command<'a>(bytes: &mut &'a [u8]) -> Option<Command<'a>> {
    let [header, parameter] = *bytes.split_off(..2)? else {
        return None;
    };
    let mut option = TransactionOption::empty();
    option.set(TransactionOption::START, header & START != 0);
    option.set(TransactionOption::STOP, header & STOP != 0);
    let size = usize::from(parameter);
    match header & COMMAND_MASK {
        SEND => Some(Command::Send(option, bytes.split_off(..size)?)),
        RECEIVE => Some(Command::Receive(option, size)),
        EXTENSION if header >> EXTENSION_SHIFT == EXTENSION_SLEEP => {
            Some(Command::Sleep(parameter))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use std::vec::Vec;

    use super::*;

    #[test]
    fn commands_have_the_format_of_the_service() {
        let mut list = CommandList::new();
        list.send(TransactionOption::START, &[0x12, 0x34]).unwrap();
        list.sleep(200).unwrap();
        list.receive(TransactionOption::START | TransactionOption::STOP, 4)
            .unwrap();
        list.receive(TransactionOption::STOP, 255).unwrap();
        let expected = [0x40, 2, 0x12, 0x34, 0x02, 200, 0xC1, 4, 0x81, 255];
        assert_eq!(list.as_bytes(), expected);
        let commands: Result<Vec<_>> = commands(&expected).collect();
        assert_eq!(
            commands.unwrap(),
            [
                Command::Send(TransactionOption::START, &[0x12, 0x34]),
                Command::Sleep(200),
                Command::Receive(TransactionOption::START | TransactionOption::STOP, 4),
                Command::Receive(TransactionOption::STOP, 255),
            ]
        );
    }

    #[test]
    fn full_list_stays_the_same() {
        let mut list = CommandList::new();
        assert_eq!(
            list.send(TransactionOption::STOP, &[0; 0xFF]),
            Err(i2c::COMMAND_LIST_FULL)
        );
        assert!(list.as_bytes().is_empty());
        list.send(TransactionOption::STOP, &[7; 0xFD]).unwrap();
        assert_eq!(list.sleep(1), Err(i2c::COMMAND_LIST_FULL));
        assert_eq!(list.as_bytes().len(), 0xFF);
    }

    #[test]
    fn damaged_lists_end_with_an_error() {
        let error = Err(sf::PRECONDITION_VIOLATION);
        for bytes in [&[0x40][..], &[0x40, 2, 1], &[0x03, 0], &[0x06, 0]] {
            assert_eq!(commands(bytes).collect::<Vec<_>>(), [error]);
        }
        let list: Vec<_> = commands(&[0x02, 5, 0x40]).collect();
        assert_eq!(list, [Ok(Command::Sleep(5)), error]);
    }
}
