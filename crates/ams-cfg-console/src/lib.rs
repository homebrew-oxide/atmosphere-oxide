// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What [`ams_cfg`] needs from the console, over the services of the system.
//!
//! [`RemoteSdCard`] opens the SD card of `fsp-srv`.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod sd_card;

pub use sd_card::RemoteSdCard;
