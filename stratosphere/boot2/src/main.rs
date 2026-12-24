// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Starts the programs of the system that have to wait for the SD card.
//!
//! The library `ams-boot2` decides what starts and in which order.

#![cfg_attr(target_os = "horizon", no_std, no_main)]
#![deny(unsafe_code)]

#[cfg(target_os = "horizon")]
mod horizon;

#[cfg(not(target_os = "horizon"))]
fn main() {}
