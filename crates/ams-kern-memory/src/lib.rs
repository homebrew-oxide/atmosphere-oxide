// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Memory of the kernel and of processes.
//!
//! The kernel has no heap. While it starts, a [`boot::BootAllocator`] hands out
//! memory for everything that has a fixed number.
//!
//! All other memory is reached through a [`linear::LinearMap`]. That is the only
//! place with code that accesses it, and the rest of the crate works with
//! addresses.

#![cfg_attr(any(target_os = "none", target_os = "horizon"), no_std)]
#![deny(unsafe_code)]

pub mod boot;
#[allow(unsafe_code)]
pub mod linear;
pub mod random;
