// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What device drivers need from the environment that they run in: data cache
//! maintenance and the mapping of device registers.
//!
//! The same driver runs in the secure monitor, on the boot processor and in user
//! processes. These differ in how they reach registers and caches, so drivers
//! take a [`DataCache`] and an [`IoMapping`] and the environment picks one.

#![no_std]
#![deny(unsafe_code)]

#[allow(unsafe_code)]
mod cache;
mod device_code;
mod io_mapping;
#[allow(unsafe_code)]
mod process;
#[allow(unsafe_code)]
mod registers;

pub use ams_svc::PhysicalAddress;

#[cfg(any(target_arch = "aarch64", target_arch = "x86", target_arch = "x86_64"))]
pub use cache::CpuCache;
#[cfg(target_arch = "aarch64")]
pub use cache::ProcessCache;
pub use cache::{DataCache, compiler_barrier};
pub use device_code::DeviceCode;
pub use io_mapping::{IdentityMapping, IoMapping, IoRegion, RegionMapping};
pub use process::{ProcessCalls, ProcessMapping, ProcessRegisters};
pub use registers::map_registers;

/// An address as a device behind the SMMU sees it.
pub type DeviceVirtualAddress = u64;
