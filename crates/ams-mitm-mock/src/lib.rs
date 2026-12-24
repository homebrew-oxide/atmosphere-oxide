// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A console for tests of the modules of `ams_mitm`. The crate is empty on the console.

#![cfg_attr(any(target_os = "horizon", target_os = "none"), no_std)]
#![deny(unsafe_code)]

#[cfg(not(any(target_os = "horizon", target_os = "none")))]
mod console;

#[cfg(not(any(target_os = "horizon", target_os = "none")))]
pub use console::{KEY_SOURCES, MockConsole, emummc_partition};
