// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) 2019 m4xw <m4x@m4xw.net>
// Copyright (c) 2019 Atmosphere-NX

//! emuMMC, which runs inside of the file system process.
//!
//! The boot loader puts this program in front of that process. It starts first,
//! changes the code behind it so that requests for the eMMC and the SD card
//! come here, and then starts the process.
//!
//! The program is empty for other systems than Horizon.

#![cfg_attr(target_os = "horizon", no_std, no_main)]
#![deny(unsafe_code)]

#[cfg(any(target_os = "horizon", test))]
#[allow(unsafe_code)]
mod cell;
#[cfg(any(target_os = "horizon", test))]
#[allow(unsafe_code)]
mod dma;

#[cfg(target_os = "horizon")]
mod card;
#[cfg(target_os = "horizon")]
#[allow(unsafe_code)]
mod code;
#[cfg(target_os = "horizon")]
#[allow(unsafe_code)]
mod console;
#[cfg(target_os = "horizon")]
mod fatal;
#[cfg(target_os = "horizon")]
#[allow(unsafe_code)]
mod file_system;
#[cfg(target_os = "horizon")]
#[allow(unsafe_code)]
mod heap;
#[cfg(target_os = "horizon")]
#[allow(unsafe_code)]
mod hooks;
#[cfg(target_os = "horizon")]
#[allow(unsafe_code)]
mod monitor;
#[cfg(target_os = "horizon")]
#[allow(unsafe_code)]
mod start;

#[cfg(not(target_os = "horizon"))]
fn main() {}
