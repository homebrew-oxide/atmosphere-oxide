// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A development computer for tests. The crate is empty on the console.
//!
//! - [`Host`] is a driver in memory, with the packets that a test sends and receives.
//! - [`Computer`] does the handshake and the flow control on top of it, so that a test only has to
//!   care about the data in the channels.

#![cfg_attr(any(target_os = "horizon", target_os = "none"), no_std)]
#![forbid(unsafe_code)]

#[cfg(not(any(target_os = "horizon", target_os = "none")))]
mod computer;
#[cfg(not(any(target_os = "horizon", target_os = "none")))]
mod host;

#[cfg(not(any(target_os = "horizon", target_os = "none")))]
pub use computer::{Computer, Rpc};
#[cfg(not(any(target_os = "horizon", target_os = "none")))]
pub use host::*;
