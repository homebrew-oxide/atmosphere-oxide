// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Allocators for system modules.
//!
//! A program names its allocator with `#[cfg_attr(target_os = "horizon", global_allocator)]`:
//!
//! - [`StaticHeap`] has its memory in the program. Most system modules use one of a few kilobytes.
//! - [`NoHeap`] is for programs that never allocate.

#![no_std]
#![deny(unsafe_code)]

#[allow(unsafe_code)]
mod static_heap;

pub use static_heap::{NoHeap, StaticHeap};
