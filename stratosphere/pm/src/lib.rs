// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The process manager.
//!
//! It starts programs with the help of the loader, divides memory and other resources between them,
//! and tells others when something happens to a process.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

extern crate alloc;

mod manager;
mod process;
mod resource_limits;
mod services;
mod startup;
mod system;
#[cfg(test)]
mod tests;

pub use manager::ProcessManager;
pub use services::{BootModeService, Service, limits};
pub use startup::register_privileged_processes;
pub use system::{Kernel, Registry, Services};
