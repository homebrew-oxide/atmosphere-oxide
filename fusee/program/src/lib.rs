// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The boot loader, without what only works on the console.
//!
//! The boot ROM starts it on the boot processor, in the internal memory. It
//! sets up the hardware, builds the packages of the system from the SD card and
//! the eMMC, and starts the secure monitor on the main processor.

#![cfg_attr(not(test), no_std)]
#![deny(unsafe_code)]

pub mod card;
pub mod cpu;
mod error;
pub mod fatal;
pub mod hardware;
mod heap;
pub mod horizon;
pub mod mailbox;
pub mod platform;
pub mod screen;
pub mod sd_card;
pub mod secure_initialize;
pub mod storage;
#[cfg(test)]
#[path = "../../../crates/ams-fat/tests/support/mod.rs"]
mod test_images;
#[cfg(test)]
mod testing;
pub mod training;

pub use error::{Error, FileError};
pub use heap::Heap;
