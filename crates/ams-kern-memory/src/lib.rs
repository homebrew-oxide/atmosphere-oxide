// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Memory of the kernel and of processes.
//!
//! The kernel has no heap. While it starts, a [`boot::BootAllocator`] hands out
//! memory for everything that has a fixed number.
//!
//! All other memory is reached through a [`linear::LinearMap`]. That is the only
//! place with code that accesses it, and the rest of the crate works with
//! addresses. So all of it also runs on the host, with simulated memory.
//!
//! [`memory::KernelMemory`] has everything that exists once: the [pools of
//! pages](pages::manager), the allocators for small objects, and the page table of
//! the kernel. [`tables`] has the page tables of processes too, with everything
//! that processes can do with their memory. A [`resource::SystemResource`] says
//! where the memory for a page table itself comes from.
//!
//! Pools, page tables and stacks use a `LightMutex`, so nothing of this can be used
//! with a lock of the scheduler or a spin lock, not even to drop it.

#![cfg_attr(any(target_os = "none", target_os = "horizon"), no_std)]
#![deny(unsafe_code)]

pub mod blocks;
pub mod boot;
pub mod device_space;
pub mod layout;
#[allow(unsafe_code)]
pub mod linear;
pub mod memory;
pub mod pages;
pub mod random;
pub mod resource;
pub mod secure;
pub mod shared;
pub mod tables;
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub mod testing;
pub mod unsafe_memory;
