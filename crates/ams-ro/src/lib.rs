// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Relocatable objects: modules that a program loads while it runs.
//!
//! - [`IRoInterface`] has the services `ldr:ro` and `ro:1`, and [`DebugMonitor`] is a session of
//!   `ro:dmnt`.
//! - [`NroHeader`] and [`NrrHeader`] are the headers of a module and of a list of allowed modules.
//! - [`exception_info`] finds the tables for exceptions of the module with some code.

#![no_std]
#![deny(unsafe_code)]

mod client;
#[allow(unsafe_code)]
mod exception_info;
mod interface;
mod types;

pub use client::DebugMonitor;
pub use exception_info::{ExceptionInfo, exception_info};
pub use interface::*;
pub use types::{
    AdditionalNroHeader, ModuleHeader, ModuleHeaderLocation, ModuleId, NroFlags, NroHeader,
    NrrCertification, NrrHeader, NrrKind, RocrtHeader,
};
