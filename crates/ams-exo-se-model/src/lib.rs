// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Software model of the security engine for host tests.
//!
//! The model does what the engine does when a driver writes to its registers.
//! It has the key table with its locks, AES, SHA-256, RSA, random numbers and
//! the context save. Locked keys ignore writes, and an operation with a locked
//! key ends with an error.
//!
//! Random numbers are the same in each run.
//!
//! It is empty in builds for the console, which have no `std`.

#![cfg_attr(any(target_os = "horizon", target_os = "none"), no_std)]
#![deny(unsafe_code)]

#[cfg(not(any(target_os = "horizon", target_os = "none")))]
mod engine;
#[cfg(not(any(target_os = "horizon", target_os = "none")))]
mod memory;

#[cfg(not(any(target_os = "horizon", target_os = "none")))]
pub use engine::{AesSlot, SecurityEngineModel};
#[cfg(not(any(target_os = "horizon", target_os = "none")))]
pub use memory::ModelMemory;
