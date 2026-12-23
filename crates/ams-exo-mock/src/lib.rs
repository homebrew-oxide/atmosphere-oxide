// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Register blocks that record what a driver does with them.
//!
//! All blocks of a [`Bus`] share one log, so tests can check the order of
//! accesses to different devices. Blocks keep what is written to them.
//! [`Block::script`] and [`Block::on_write`] add the behavior of a device.
//!
//! It is empty in builds for the console, which have no `std`.

#![cfg_attr(any(target_os = "horizon", target_os = "none"), no_std)]
#![forbid(unsafe_code)]

#[cfg(not(any(target_os = "horizon", target_os = "none")))]
mod block;

#[cfg(not(any(target_os = "horizon", target_os = "none")))]
pub use block::{Block, Bus, Clock, Event};
