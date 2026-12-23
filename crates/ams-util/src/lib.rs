// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Containers, bit fields and small helpers that `core` does not have.

#![no_std]
#![deny(unsafe_code)]

pub mod align;
mod bit_flag_set;
mod bit_pack;
mod bit_set;
mod bounded_map;
mod fixed_map;
mod format;
mod four_cc;
pub mod intrusive;
mod scope_guard;
mod time_span;
mod timer;
mod tiny_mt;
mod uuid;

pub use bit_flag_set::BitFlagSet;
pub use bit_set::{BitSet, Word};
pub use bounded_map::BoundedMap;
pub use fixed_map::{FixedMap, InsertError};
pub use format::{BufferWriter, format_to};
pub use four_cc::{four_cc, reverse_four_cc};
pub use scope_guard::ScopeGuard;
pub use time_span::{TimeSpan, scale_up};
pub use timer::Timer;
pub use tiny_mt::{TinyMt, TinyMtState};
pub use uuid::Uuid;

pub const KIB: usize = 1024;
pub const MIB: usize = 1024 * KIB;
pub const GIB: usize = 1024 * MIB;
