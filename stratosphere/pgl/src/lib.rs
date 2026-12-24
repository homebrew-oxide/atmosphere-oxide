// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The program launcher.
//!
//! It asks the process manager to start programs for the rest of the system, tells its clients what
//! happens to them, and starts the program that writes a report when one of them crashes.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod launcher;
mod observer;
mod package;
mod service;
mod system;

pub use launcher::Launcher;
pub use observer::Subscription;
pub use service::{ShellService, limits};
pub use system::{Setting, System};

#[cfg(test)]
mod tests;
