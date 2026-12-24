// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! How the boot loader and its programs for memory training work together.
//!
//! These programs are too big to be in memory all the time. The boot loader
//! reads the one for its SoC from the SD card and calls it like a function.

use ams_fusee_core::package3::Package3;
use ams_fusee_mtc::Error as TrainingError;

use crate::Error;
use crate::horizon::PROGRAM_AREA_SIZE;

/// The part of the program for Mariko that the boot loader restores to call it
/// a second time. The monitor needs the rest of the memory by then.
pub const RESTORED_SIZE: usize = 0x1_2000;

const _: () = assert!(
    Package3::TRAINING_ERISTA.end - Package3::TRAINING_ERISTA.start == PROGRAM_AREA_SIZE
        && Package3::TRAINING_MARIKO.end - Package3::TRAINING_MARIKO.start == PROGRAM_AREA_SIZE
);

/// What a training program can do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Command {
    #[doc(alias = "DoMemoryTrainingErista")]
    #[doc(alias = "DoMemoryTrainingMariko")]
    Train,
    #[doc(alias = "RestoreMemoryClockRateMariko")]
    RestoreClockRate,
}

impl Command {
    pub const fn from_number(number: u32) -> Option<Self> {
        match number {
            0 => Some(Self::Train),
            1 => Some(Self::RestoreClockRate),
            _ => None,
        }
    }
}

/// Makes the number that a training program returns.
pub const fn to_status(result: Result<(), TrainingError>) -> u32 {
    let (kind, value) = match result {
        Ok(()) => (0, 0),
        Err(TrainingError::UnknownMemory(id)) => (1, id),
        Err(TrainingError::WrongMemoryType) => (2, 0),
        Err(TrainingError::InvalidPllDivider(divider)) => (3, divider),
    };
    kind | value << 8
}

/// Reads the number that a training program returned.
pub const fn from_status(status: u32) -> Result<(), TrainingError> {
    let value = status >> 8;
    match status & 0xFF {
        0 => Ok(()),
        1 => Err(TrainingError::UnknownMemory(value)),
        2 => Err(TrainingError::WrongMemoryType),
        _ => Err(TrainingError::InvalidPllDivider(value)),
    }
}

/// Checks that a training program was built together with the boot loader, which
/// knows the hash that the program ends with.
pub fn check_version(program: &[u8; PROGRAM_AREA_SIZE], hash: u32) -> Result<(), Error> {
    let training = u32::from_le_bytes(*program.last_chunk().unwrap());
    if training != hash {
        return Err(Error::WrongTraining {
            program: hash,
            training,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_keep_their_meaning() {
        for result in [
            Ok(()),
            Err(TrainingError::UnknownMemory(0x22)),
            Err(TrainingError::WrongMemoryType),
            Err(TrainingError::InvalidPllDivider(31)),
        ] {
            assert_eq!(from_status(to_status(result)), result);
        }
        for command in [Command::Train, Command::RestoreClockRate] {
            assert_eq!(Command::from_number(command as u32), Some(command));
        }
        assert_eq!(Command::from_number(2), None);
    }

    #[test]
    fn finds_programs_of_other_versions() {
        let mut program = [0; PROGRAM_AREA_SIZE];
        program[PROGRAM_AREA_SIZE - 4..].copy_from_slice(&[4, 3, 2, 1]);
        assert_eq!(check_version(&program, 0x0102_0304), Ok(()));
        assert_eq!(
            check_version(&program, 0),
            Err(Error::WrongTraining {
                program: 0,
                training: 0x0102_0304
            })
        );
    }
}
