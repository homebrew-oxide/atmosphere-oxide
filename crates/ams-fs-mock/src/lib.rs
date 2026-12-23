// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A file system in memory for tests. The crate is empty on the console.

#![cfg_attr(any(target_os = "horizon", target_os = "none"), no_std)]
#![forbid(unsafe_code)]

#[cfg(not(any(target_os = "horizon", target_os = "none")))]
mod file_system;

#[cfg(not(any(target_os = "horizon", target_os = "none")))]
pub use file_system::MockFileSystem;
