// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What [`ams_cfg`] needs from the console, over the services of the system.
//!
//! - [`RemoteSdCard`] opens the SD card of `fsp-srv`.
//! - [`RemoteConsole`] reads the buttons of `hid`.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod console;
mod sd_card;

pub use console::RemoteConsole;
pub use sd_card::RemoteSdCard;
