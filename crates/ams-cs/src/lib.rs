// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Commands for a console that is connected to a computer.
//!
//! [`Commands`] answers what a [`ShellServer`](ams_scs::ShellServer) receives: the version of the
//! system and images of the screen.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod commands;

use ams_ncm_types::{ProgramLocation, StorageId, SystemProgramId};
use ams_pm::LaunchFlags;
use ams_results::Result;
use ams_scs::launch_program;

pub use commands::{Commands, Console, Platform};

/// Starts the program that gives a computer access to files, and returns the ID of its process.
///
/// The console works without it, so callers can ignore an error.
#[doc(alias = "InitializeTargetIoServer")]
pub fn start_target_io_server(loader: &ams_ldr::Shell, launcher: &ams_pgl::Shell) -> Result<u64> {
    let location = ProgramLocation::new(SystemProgramId::DEV_SERVER.into(), StorageId::NONE);
    launch_program(loader, launcher, location, &[], LaunchFlags::empty())
}
