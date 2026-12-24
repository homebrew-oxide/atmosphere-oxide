// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Allocators for system modules.
//!
//! A program names its allocator with `#[cfg_attr(target_os = "horizon", global_allocator)]`:
//!
//! - [`StaticHeap`] has its memory in the program. Most system modules use one of a few kilobytes.
//! - [`StandardAllocator`] is for programs with many blocks, or with memory that they get later.
//!   [`StaticMemory`] can be its memory.
//! - [`NoHeap`] is for programs that never allocate.

#![no_std]
#![deny(unsafe_code)]

mod page_table;
#[allow(unsafe_code)]
mod standard_allocator;
#[allow(unsafe_code)]
mod static_heap;
#[allow(unsafe_code)]
mod static_memory;
#[allow(unsafe_code)]
mod thread_cache;

pub use standard_allocator::{AllocatorSummary, StandardAllocator};
pub use static_heap::{NoHeap, StaticHeap};
pub use static_memory::StaticMemory;
