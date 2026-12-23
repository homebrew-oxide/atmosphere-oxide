// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Program launcher: starts programs for the rest of the system and reports crashes.
//!
//! [`Shell`] is a session of the service `pgl`, which exists since 10.0.0. The interfaces are twice
//! here, because the service changed its protocol in 12.0.0: [`cmif`] is for the versions before,
//! and [`tipc`] for those since then.

#![no_std]
#![forbid(unsafe_code)]

mod client;
mod interface;
mod types;

pub use client::{EventObserver, Shell};
pub use interface::{cmif, tipc};
pub use types::{LaunchFlags, ProgramLaunchProperty, SnapShotDumpType};
