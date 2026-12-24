// SPDX-License-Identifier: IJG
// Copyright (C) 1991-2020, Thomas G. Lane, Guido Vollbeding.

//! Decodes and encodes baseline JPEG files. The pixels and the files are the same as with
//! libjpeg-turbo and its accurate integer DCT.
//!
//! [`Decoder`] and [`Encoder`] work on one row at a time and only have the rows in memory that they
//! need.
//!
//! This is a translation of parts of the software of the Independent JPEG Group to Rust. Files with
//! several scans, which includes all progressive ones, and files with arithmetic coding are not
//! supported.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod color;
mod component;
mod dct;
mod decoder;
mod encoder;
mod huffman;
mod input;
mod markers;
mod tables;

use alloc::vec::Vec;
use core::fmt;

pub use decoder::{DecodeOptions, Decoder};
pub use encoder::Encoder;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// The file is damaged.
    Damaged,
    /// The file uses a part of the standard that this crate does not have.
    Unsupported,
    OutOfMemory,
    /// The function for the output did not take the data.
    OutputFull,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Damaged => "the JPEG file is damaged",
            Self::Unsupported => "this kind of JPEG file is not supported",
            Self::OutOfMemory => "there is not enough memory",
            Self::OutputFull => "there is no room for the output",
        })
    }
}

impl core::error::Error for Error {}

type Result<T = ()> = core::result::Result<T, Error>;

/// The size of files is not trusted, so there may be too little memory for it.
fn zeroed(size: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(size)
        .map_err(|_| Error::OutOfMemory)?;
    bytes.resize(size, 0);
    Ok(bytes)
}
