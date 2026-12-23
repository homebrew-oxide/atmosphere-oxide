// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The boot loader, without what only works on the console.
//!
//! The boot ROM starts it on the boot processor, in the internal memory. It
//! sets up the hardware, builds the packages of the system from the SD card and
//! the eMMC, and starts the secure monitor on the main processor.

#![no_std]
#![deny(unsafe_code)]

#[cfg(test)]
extern crate std;

pub mod cpu;
pub mod platform;
pub mod sd_card;
pub mod secure_initialize;
#[cfg(test)]
mod testing;
