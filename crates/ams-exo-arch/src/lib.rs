// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What programs at EL3 need from the main processor, a Cortex-A57.
//!
//! It is empty in builds for everything else.

#![no_std]
#![cfg(all(target_os = "none", target_arch = "aarch64"))]

pub mod cache;
pub mod core;
mod lock;
mod registers;
pub mod start;
pub mod translation;

pub use lock::{SpinLock, SpinLockGuard};
