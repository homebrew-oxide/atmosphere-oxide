// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The storages that content archives consist of, and the buffers behind them.
//!
//! - [`buffers`] has the buffer manager, which keeps caches until somebody needs their memory.
//! - [`PooledBuffer`] is memory for a short time, for transfers from and to devices.

#![no_std]
#![deny(unsafe_code)]

extern crate alloc;
#[cfg(test)]
extern crate std;

pub mod buffers;
mod pooled_buffer;

pub use pooled_buffer::*;
