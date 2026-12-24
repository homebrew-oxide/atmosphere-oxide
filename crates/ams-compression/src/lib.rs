// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Compression without allocation.
//!
//! - [`blz`] has the segments of initial processes. The compressed data is at the start of the
//!   buffer, and the output ends at its end.
//! - [`lz4`] has blocks, and the frames that `ro` uses.
//! - [`zstd`] has Zstandard, also with the entropy tables of the executables for newer systems.
//!
//! The last two can also decompress in place. The compressed data is at the end of the buffer
//! then, and the output begins at its start. If the output would overwrite data that is still
//! needed, the result is an error.
//!
//! After an error the contents of the output are arbitrary.

#![no_std]
#![forbid(unsafe_code)]

#[cfg(test)]
extern crate std;

pub mod blz;
pub mod lz4;
mod writer;
mod xxhash;
pub mod zstd;

use core::fmt;

/// Why data cannot be compressed or decompressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// The data has another format.
    UnknownFormat,
    /// The data needs a dictionary or another feature that nothing in the system uses.
    Unsupported,
    /// The data is damaged.
    Corrupted,
    /// There is not enough room for the output.
    NoRoom,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::UnknownFormat => "unknown format",
            Self::Unsupported => "unsupported feature",
            Self::Corrupted => "corrupted data",
            Self::NoRoom => "not enough room for the output",
        })
    }
}

impl core::error::Error for Error {}

/// Repeats the output from `offset` bytes before `position`.
fn copy_match(output: &mut [u8], position: usize, offset: usize, size: usize) -> Result<(), Error> {
    if offset == 0 {
        return Err(Error::Corrupted);
    }
    let start = position.checked_sub(offset).ok_or(Error::Corrupted)?;
    if output.len() - position < size {
        return Err(Error::NoRoom);
    }
    // The copy can overlap itself. Every round doubles the part that is there already.
    let mut done = 0;
    while done < size {
        let count = (size - done).min(offset + done);
        output.copy_within(start..start + count, position + done);
        done += count;
    }
    Ok(())
}
