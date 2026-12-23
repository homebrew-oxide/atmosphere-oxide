// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The storages that content archives consist of, and the buffers behind them.
//!
//! - [`buffers`] has the buffer manager, which keeps caches until somebody needs their memory.
//! - [`BufferedStorage`] keeps blocks of another storage in such caches.
//! - [`PooledBuffer`] is memory for a short time, for transfers from and to devices.

#![no_std]
#![deny(unsafe_code)]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod add_counter;
mod buffered_storage;
pub mod buffers;
mod pooled_buffer;
mod speed_emulation;
mod thread_priority;

pub use add_counter::add_counter;
pub use buffered_storage::BufferedStorage;
pub use pooled_buffer::*;
pub use speed_emulation::{set_speed_emulation_mode, speed_emulation_mode};
pub use thread_priority::{AccessMode, ScopedThreadPriorityChanger};
