// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What all modules of `ams_mitm` share.
//!
//! - A [`Module`] is a part of the program with a thread of its own.
//! - [`initialization`] prepares the SD card, the backups and the settings on another thread. Most
//!   modules call [`wait_initialized`] before they serve anybody.
//! - [`sd_card`] opens files, and [`SD_CARD`] knows the flags of programs.
//! - [`prodinfo`] has the calibration data that programs see.
//! - [`settings`] has the settings on the SD card.
//! - [`reboot`] restarts the console.
//! - [`install_mitm`] puts a server between a service and its clients.
//! - [`console`] returns the [`Console`], which tests replace.
//!
//! An error on the SD card never stops the program. It goes to the log, and the defaults count.

#![cfg_attr(not(test), no_std)]
#![deny(unsafe_code)]

extern crate alloc;
#[cfg(test)]
extern crate self as ams_mitm_core;

mod calibration;
mod console;
pub mod initialization;
// The crate `ams-mitm-mock` depends on this one, so its types do not fit into unit tests.
#[cfg(test)]
#[path = "../../ams-mitm-mock/src/console.rs"]
#[allow(dead_code)]
mod mock;
mod module;
pub mod prodinfo;
mod query;
pub mod reboot;
pub mod sd_card;
pub mod settings;
mod text;

#[cfg(target_os = "horizon")]
pub use console::Horizon;
pub use console::{Console, RebootTarget, console};
pub use initialization::{BisKeySources, is_initialized, set_up, wait_initialized};
pub use module::{Module, run_modules};
pub use query::install_mitm;
pub use sd_card::SD_CARD;
