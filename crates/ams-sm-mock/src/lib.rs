// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A service manager for tests. It connects services, the servers in front of them, and clients that
//! can claim to be any program. The crate is empty on the console.

#![cfg_attr(any(target_os = "horizon", target_os = "none"), no_std)]
#![forbid(unsafe_code)]

#[cfg(not(any(target_os = "horizon", target_os = "none")))]
mod services;

#[cfg(not(any(target_os = "horizon", target_os = "none")))]
pub use services::{MockServices, spawn};
