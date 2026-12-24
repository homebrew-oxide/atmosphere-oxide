// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The program that turns the files of programs into processes.
//!
//! For each program the process manager first asks for the [`ProgramInfo`](ams_ldr::ProgramInfo),
//! then it pins the program, and then it gets a process that has all modules but does not run yet.
//! Users can replace files of programs and patch their modules.

#![cfg_attr(not(test), no_std)]
#![deny(unsafe_code)]

extern crate alloc;

mod arguments;
mod capabilities;
mod code;
mod launch_record;
mod loader;
mod meta;
mod modules;
mod patches;
mod pins;
mod process;
#[allow(unsafe_code)]
mod system;
#[cfg(test)]
mod tests;

#[cfg(target_os = "horizon")]
use ams_crypto_arm64::Sha256;
#[cfg(not(target_os = "horizon"))]
type Sha256 = ams_crypto::Sha256;

pub use loader::Loader;
pub use meta::AcidModuli;
pub use system::System;

/// How many sessions the services have.
pub mod limits {
    #[doc(alias = "ProcessManagerMaxSessions")]
    pub const PROCESS_MANAGER: usize = 1;
    #[doc(alias = "ShellMaxSessions")]
    pub const SHELL: usize = 3;
    #[doc(alias = "DebugMonitorMaxSessions")]
    pub const DEBUG_MONITOR: usize = 3;
    /// One more session tells a client that there are no more.
    #[doc(alias = "MaxSessions")]
    pub const SESSIONS: usize = PROCESS_MANAGER + SHELL + DEBUG_MONITOR + 1;
    pub const POINTER_BUFFER_SIZE: usize = 0x420;
}
