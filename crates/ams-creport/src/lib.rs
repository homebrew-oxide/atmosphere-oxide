// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Reports about crashes of programs.
//!
//! The kernel starts the program with the ID of a process that crashed. [`run`] attaches to the
//! process as a debugger, saves a report to the SD card, ends the process and shows the crash on the
//! screen if it was not an application.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod arguments;
mod file;
mod modules;
mod process;
mod report;
mod services;
mod threads;
mod writer;

pub use arguments::Arguments;
pub use report::{Crash, CrashReport};
pub use services::{IDevelopInterface, IScreenShotControlService, run};

/// Returns the text before the first zero.
fn until_zero(bytes: &[u8]) -> &[u8] {
    bytes.split(|&byte| byte == 0).next().unwrap_or_default()
}
