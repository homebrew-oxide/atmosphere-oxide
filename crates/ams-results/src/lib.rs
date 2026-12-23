// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Result codes shared by every Atmosphere component.
//!
//! A failure is an [`Error`]: a 9-bit module, a 13-bit description and 10
//! reserved bits. Success has no representation of its own, so fallible code
//! returns [`Result`], which is ABI compatible with the raw 32-bit code.
//!
//! Every module of the system has a submodule here with its errors as
//! constants. A group of errors is an [`ErrorRange`], or a [`RangedError`] if
//! the group itself is also a valid error:
//!
//! ```
//! use ams_results::{Error, fs};
//!
//! let error: Error = fs::SD_CARD_NOT_PRESENT;
//! assert!(fs::SD_CARD_ACCESS_FAILED.contains(error));
//! assert_eq!(error.to_string(), "2002-2001");
//! match error.code() {
//!     fs::SD_CARD_NOT_PRESENT => {}
//!     _ => unreachable!(),
//! }
//! ```

#![no_std]
#![forbid(unsafe_code)]

mod error;
mod macros;
mod modules;

pub use error::{Error, ErrorName, ErrorRange, Module, RangedError};
pub use modules::*;

/// The outcome of a fallible operation.
///
/// `Result<()>` has the layout and ABI of the raw `u32` code, with zero for
/// success.
pub type Result<T = (), E = Error> = core::result::Result<T, E>;

const _: () = assert!(size_of::<Result>() == size_of::<u32>());
