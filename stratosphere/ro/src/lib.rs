// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The service that loads modules into programs while they run.
//!
//! A program first registers lists (NRR) with the hashes of the modules that it may load. Two
//! signatures protect each list. Then the program gives this service the memory with a module
//! (NRO), which becomes code at a random address if its hash is in one of the lists.

#![cfg_attr(not(test), no_std)]
#![deny(unsafe_code)]

extern crate alloc;

#[allow(unsafe_code)]
mod modules;
mod nro;
mod nrr;
mod services;
#[allow(unsafe_code)]
mod system;
#[cfg(test)]
mod tests;

#[cfg(target_os = "horizon")]
use ams_crypto_arm64::Sha256;
#[cfg(not(target_os = "horizon"))]
type Sha256 = ams_crypto::Sha256;

pub use modules::RelocatableObjects;
pub use nrr::CertificationModuli;
pub use services::{DebugMonitorService, RoService, limits};
pub use system::System;
