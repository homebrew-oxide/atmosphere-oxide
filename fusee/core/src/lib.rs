// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The parts of the boot loader that do not depend on how it runs.
//!
//! The boot loader takes package 1 and package 2 of the installed system and
//! builds a new package 2 from them, with its own kernel and processes. All
//! input is on the SD card or the eMMC, so everything here checks sizes and
//! offsets before it uses them.

#![no_std]
#![forbid(unsafe_code)]

#[cfg(any(test, feature = "testing"))]
extern crate std;

mod blz;
pub mod emummc;
mod error;
pub mod fs_version;
pub mod ini;
pub mod keys;
pub mod package1;
pub mod package2;
pub mod package3;
pub mod process;
pub mod settings;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
pub mod warmboot;

pub use error::{Error, Result};
