// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The file formats of the release: KIP, NSP, NSO, NPDM, PFS0, RomFS, NRO, the boot
//! images, `package3` and ZIP, and the build of the whole release. [`keys`] prepares an input of the build.
//!
//! The formats work on byte slices. Only [`dist`], [`release`] and the command
//! line program touch files.
//!
//! It is empty in builds for the console, which have no `std`.

#![cfg_attr(any(target_os = "horizon", target_os = "none"), no_std)]
#![cfg(not(any(target_os = "horizon", target_os = "none")))]
#![forbid(unsafe_code)]

pub mod blz;
mod caps;
mod check;
mod descriptor;
pub mod dist;
pub mod elf;
pub mod image;
pub mod keys;
pub mod kip;
pub mod npdm;
pub mod nro;
pub mod nso;
pub mod nsp;
pub mod package3;
pub mod pfs0;
pub mod regions;
pub mod release;
pub mod romfs;
pub mod splash;
pub mod zip;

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

fn u32_of(value: usize) -> Result<u32> {
    u32::try_from(value).map_err(|_| Error::new("a size does not fit into 32 bits"))
}

fn put_u32(out: &mut [u8], offset: usize, value: u32) {
    out[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_u64(out: &mut [u8], offset: usize, value: u64) {
    out[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}

fn get_u32(data: &[u8], offset: usize) -> Result<u32> {
    offset
        .checked_add(4)
        .and_then(|end| data.get(offset..end))
        .map(|bytes| u32::from_le_bytes(bytes.try_into().expect("four bytes")))
        .ok_or_else(|| Error::new("the input is too short"))
}
