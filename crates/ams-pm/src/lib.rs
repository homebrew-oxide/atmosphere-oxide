// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Process manager: starts programs, watches them and tells others about them.
//!
//! - [`Shell`] is a session of `pm:shell`, which starts and ends processes.
//! - [`DebugMonitor`] is a session of `pm:dmnt`, for debuggers.
//! - [`Information`] is a session of `pm:info`, which knows the programs of processes.
//! - [`BootModes`] is a session of `pm:bm`.
//! - The traits with an `I` are the interfaces, for the server and for programs in between.

#![no_std]
#![forbid(unsafe_code)]

mod client;
mod interface;
mod types;

pub use client::{BootModes, DebugMonitor, Information, ProcessDetails, Shell};
pub use interface::*;
pub use types::{
    BootMode, LaunchFlags, LaunchFlagsDeprecated, ProcessEvent, ProcessEventDeprecated,
    ProcessEventInfo, ResourceLimitGroup, ResourceLimitValue,
};
