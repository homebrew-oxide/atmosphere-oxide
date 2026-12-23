// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Supervisor calls of the Horizon kernel: numbers, types and calling
//! convention.
//!
//! The types with one layout are in the root. [`lp64`] and [`ilp32`] have the
//! ones that depend on the size of a pointer, and [`aarch64`] and [`aarch32`]
//! the ones that depend on the processor state. Names of values are the ones
//! from upstream in upper case, so `MemoryState_CodeData` is
//! [`MemoryState::CODE_DATA`].
//!
//! [`for_each_call!`] lists every call. [`call_wrappers!`] uses it to connect
//! typed handlers in a kernel to the registers of the caller.

#![no_std]
#![deny(unsafe_code)]

pub mod aarch32;
pub mod aarch64;
pub mod abi;
mod calls;
mod debug;
mod device;
mod handle;
pub mod ilp32;
#[cfg(target_has_atomic = "32")]
pub mod ipc;
pub mod lp64;
pub mod memory_map;
mod pointer;
#[cfg(target_has_atomic = "64")]
mod thread_local_region;
mod tick;
mod types;
mod version;

pub use ams_results::Result;
pub use calls::SvcId;
pub use debug::{DebugInfo, SpecificException};
pub use device::{DeviceName, IoPoolType, required_non_secure_system_memory_size};
pub use handle::{ARGUMENT_HANDLE_COUNT_MAX, Handle, WAIT_INFINITE};
pub use pointer::{Address, Size, UserPointer, UserPointerMut};
#[cfg(target_has_atomic = "64")]
pub use thread_local_region::ThreadLocalRegion;
#[cfg(any(target_arch = "aarch64", target_feature = "v7"))]
pub use thread_local_region::thread_local_region;
pub use tick::{TICKS_PER_SECOND, Tick};
pub use types::*;
pub use version::KernelVersion;

pub type ProgramId = u64;
pub type PhysicalAddress = u64;

/// The entry point of a thread.
pub type ThreadFunc = Address;
