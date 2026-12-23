// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

pub type Result<T> = core::result::Result<T, Error>;

/// Why the boot loader cannot go on. The text is for the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    DamagedConfiguration,
    InvalidEmummcSettings,
    InvalidPartitionTable,
    TooManyPartitions,
    MissingPackage2,
    WrongMasterKeys,
    UnknownKeyGeneration(usize),
    DamagedPackage1,
    InvalidPackage1,
    UnknownPackage1,
    InvalidWarmboot,
    MissingWarmboot,
    InvalidPackage2,
    DamagedPackage3,
    DamagedKip,
    TooManyKips,
    DamagedFs,
    MissingInitialProcesses,
    MissingFs,
    UnknownFs,
    InvalidEmummcKip,
    InvalidMesosphere,
    UnknownMesosphere,
    InitialProcessesTooBig(usize),
    Package2TooBig,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::DamagedConfiguration => "Failed to parse the configuration!",
            Self::InvalidEmummcSettings => "Invalid emummc setting!",
            Self::InvalidPartitionTable => "Invalid GPT!",
            Self::TooManyPartitions => "Too many GPT entries",
            Self::MissingPackage2 => "Failed to initialize Package2",
            Self::WrongMasterKeys => "Failed to derive master keys!",
            Self::UnknownKeyGeneration(generation) => {
                return write!(f, "Unknown key generation {generation}!");
            }
            Self::DamagedPackage1 => "Package1 seems corrupt!",
            Self::InvalidPackage1 => "Invalid package1 magic!",
            Self::UnknownPackage1 => "Unable to identify package1!",
            Self::InvalidWarmboot => "Package1 warmboot firmware seems invalid!",
            Self::MissingWarmboot => "Failed to locate warmboot firmware!",
            Self::InvalidPackage2 => "Package2 meta is invalid!",
            Self::DamagedPackage3 => "package3 seems corrupted!",
            Self::DamagedKip => "KIP seems corrupted!",
            Self::TooManyKips => "Too many KIPs!",
            Self::DamagedFs => "FS seems corrupted!",
            Self::MissingInitialProcesses => "Failed to find INI1!",
            Self::MissingFs => "Failed to find FS!",
            Self::UnknownFs => "Failed to identify FS!",
            Self::InvalidEmummcKip => "Invalid emummc kip!",
            Self::InvalidMesosphere => "Invalid mesosphere metadata layout!",
            Self::UnknownMesosphere => "Unknown mesosphere metadata version!",
            Self::InitialProcessesTooBig(size) => {
                return write!(f, "INI is too big! (0x{size:08x})");
            }
            Self::Package2TooBig => "Package2 is too big!",
        })
    }
}

impl core::error::Error for Error {}
