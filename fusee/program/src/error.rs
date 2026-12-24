// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

/// What can go wrong with a file on the SD card.
pub type FileError = ams_fat::Error<ams_results::Error>;

/// Why the console does not start, with the text for the screen.
#[derive(Clone, Copy, Debug, PartialEq)]
#[doc(alias = "ShowFatalError")]
pub enum Error {
    /// A package or a setting is damaged or not supported.
    Content(ams_fusee_core::Error),
    /// The settings in a file are damaged.
    Settings(&'static str),
    /// A device does not work.
    Device(&'static str, ams_results::Error),
    Mount(FileError),
    Open(&'static str, FileError),
    Read(&'static str, FileError),
    Save(&'static str, FileError),
    /// A file is too big, or does not have the size that it must have.
    FileSize(&'static str, u64),
    /// Something is not completely in the storage of the system.
    OutsideOfStorage(&'static str),
    /// The training program is from another version of the boot loader.
    WrongTraining {
        program: u32,
        training: u32,
    },
    /// There are no settings for the memory with this number.
    UnknownMemory(u32),
    Training(ams_fusee_mtc::Error),
    KeyFirmware,
    /// The build got no keys.
    MissingKeys,
    /// The build got no training programs.
    MissingTraining,
    OutOfMemory,
}

impl From<ams_fusee_core::Error> for Error {
    fn from(error: ams_fusee_core::Error) -> Self {
        Self::Content(error)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Content(error) => error.fmt(f),
            Self::Settings(path) => write!(f, "Failed to parse {path}!"),
            Self::Device(action, error) => write!(f, "Failed to {action}: {error}"),
            Self::Mount(error) => write!(f, "Failed to mount the SD card: {error}"),
            Self::Open(path, error) => write!(f, "Failed to open {path}: {error}"),
            Self::Read(path, error) => write!(f, "Failed to read {path}: {error}"),
            Self::Save(path, error) => write!(f, "Failed to save {path}: {error}"),
            Self::FileSize(path, size) => write!(f, "{path} has a wrong size ({size:#x})!"),
            Self::OutsideOfStorage(name) => write!(f, "The storage ends before {name}!"),
            Self::WrongTraining { program, training } => write!(
                f,
                "Incorrect fusee version! (program={program:#010x}, mtc={training:#010x})"
            ),
            Self::UnknownMemory(id) => write!(f, "There are no settings for DRAM id {id}!"),
            Self::Training(error) => write!(f, "Failed to train the memory: {error}"),
            Self::KeyFirmware => f.write_str("Failed to run tsec_keygen firmware!"),
            Self::MissingKeys => f.write_str("This build has no key sources!"),
            Self::MissingTraining => f.write_str("This build has no training programs!"),
            Self::OutOfMemory => f.write_str("Out of memory!"),
        }
    }
}

impl core::error::Error for Error {}
