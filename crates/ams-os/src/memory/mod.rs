// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Memory from the kernel, and memory that several processes use.
//!
//! - [`MemoryBlock`] is memory that only this process uses, from the heap of the process or from one
//!   of the pools that other hardware can access.
//! - [`SharedMemory`], [`TransferMemory`] and [`IoRegion`] are objects of the kernel that can be
//!   mapped. Others can change the memory at any time, so they copy data in and out.
//! - [`ProcessMemory`] and [`map_process_code_memory`] work on the memory of another process.
//! - [`VirtualAddressMemory`] separates addresses from memory, for programs with a system resource.
//!
//! Everything except the last one ends up at a random address with unmapped pages around it.

mod block;
mod object;
#[cfg(target_os = "horizon")]
mod process;
mod virtual_address;

pub use block::{
    MEMORY_BLOCK_UNIT_SIZE, MemoryBlock, memory_heap_address, memory_heap_size,
    set_memory_heap_size,
};
pub use object::{
    DataKind, MemoryObject, ObjectKind, Shared, SharedMemory, Transfer, TransferMemory,
    versioned_size,
};
#[cfg(target_os = "horizon")]
pub use object::{Io, IoRegion};
#[cfg(target_os = "horizon")]
pub use process::{
    ProcessMemory, map_process_code_memory, set_process_memory_permission,
    unmap_process_code_memory,
};
pub use virtual_address::{VirtualAddressMemory, VirtualAddressMemoryUsage};

use ams_results::{Error, Result};
use ams_svc::{MemoryAttribute, MemoryInfo, MemoryPermission};
use ams_svc_user::query_memory;

use crate::{MEMORY_PAGE_SIZE, abort_with, expect_success};

/// Turns errors of the kernel into errors of this crate, and panics because of others.
#[doc(alias = "R_CONVERT")]
#[track_caller]
fn convert(result: Result, errors: &[(Error, Error)]) -> Result {
    result.map_err(
        |error| match errors.iter().find(|(from, _)| *from == error) {
            Some((_, to)) => *to,
            None => abort_with(error),
        },
    )
}

/// Panics unless the size is one that the kernel can map.
#[track_caller]
fn check_size(size: usize) {
    let is_valid = size > 0 && size.is_multiple_of(MEMORY_PAGE_SIZE);
    assert!(is_valid, "the size must be a multiple of a page");
}

/// Calls `change` for every part of a range that has the same properties, until it fails.
fn for_each_part(
    memory: *mut [u8],
    mut change: impl FnMut(MemoryInfo, *mut u8, usize) -> Result,
) -> Result {
    let mut start = memory.cast::<u8>();
    let mut rest = memory.len();
    while rest > 0 {
        let (info, _) = query_memory(start.addr())?;
        let size = rest.min((info.base_address + info.size) as usize - start.addr());
        change(info, start, size)?;
        start = start.wrapping_add(size);
        rest -= size;
    }
    Ok(())
}

/// A range of addresses in a process.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProcessMemoryRegion {
    pub address: u64,
    pub size: u64,
}

/// Allows no access, reads, or reads and writes to memory of this process.
///
/// # Panics
///
/// Panics if the kernel refuses, for example because the range is not made of whole pages.
///
/// # Safety
///
/// No live reference may need an access that the new permission forbids.
#[doc(alias = "SetMemoryPermission")]
pub unsafe fn set_memory_permission(memory: *mut [u8], permission: MemoryPermission) {
    expect_success(for_each_part(memory, |info, start, size| {
        if info.permission == permission {
            return Ok(());
        }
        // SAFETY: The caller upholds the contract.
        unsafe { ams_svc_user::set_memory_permission(start, size, permission) }
    }));
}

/// Turns the cache off or on for memory of this process.
///
/// # Panics
///
/// Panics if the kernel refuses, for example because the range is not made of whole pages.
///
/// # Safety
///
/// The caller must own the memory. Atomics must not be used on it while it is uncached.
#[doc(alias = "SetMemoryAttribute")]
pub unsafe fn set_memory_uncached(memory: *mut [u8], is_uncached: bool) {
    let mask = MemoryAttribute::UNCACHED;
    let value = match is_uncached {
        true => mask,
        false => MemoryAttribute::empty(),
    };
    expect_success(for_each_part(memory, |info, start, size| {
        if info.attribute & mask == value {
            return Ok(());
        }
        // SAFETY: The caller upholds the contract.
        unsafe { ams_svc_user::set_memory_attribute(start, size, mask, value) }
    }));
}
