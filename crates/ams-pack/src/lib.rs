// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The file formats of programs for the console: KIP, NSP, NSO, NPDM, PFS0 and
//! RomFS.
//!
//! The formats work on byte slices. Only the command line program touches files.
//!
//! It is empty in builds for the console, which have no `std`.

#![cfg_attr(any(target_os = "horizon", target_os = "none"), no_std)]
#![cfg(not(any(target_os = "horizon", target_os = "none")))]
#![forbid(unsafe_code)]

pub mod blz;
mod caps;
mod check;
#[cfg(feature = "cli")]
pub mod command;
mod descriptor;
pub mod elf;
pub mod fields;
pub mod kip;
pub mod npdm;
pub mod nso;
pub mod nsp;
pub mod pfs0;
pub mod romfs;

use std::fmt;
use std::path::Path;

pub use descriptor::Descriptor;

/// What went wrong, as text for the person who runs the tool.
#[derive(Debug)]
pub struct Error(String);

impl Error {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

/// Reads a file and names it in the error.
pub fn read(path: &Path) -> Result<Vec<u8>> {
    std::fs::read(path).map_err(|error| Error::new(format!("{}: {error}", path.display())))
}

/// Writes a file and names it in the error.
pub fn write(path: &Path, data: &[u8]) -> Result<()> {
    std::fs::write(path, data).map_err(|error| Error::new(format!("{}: {error}", path.display())))
}
