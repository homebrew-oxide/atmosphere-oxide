// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The memory of other processes.
//!
//! Handles of this process itself are not allowed here, because the functions would pull memory away
//! from under the program.

use core::ops::Range;
use core::ptr::{slice_from_raw_parts_mut, with_exposed_provenance_mut};

use ams_results::{Error, Result, os, svc};
use ams_svc::{Handle, MemoryAttribute, MemoryPermission, MemoryState};
use ams_svc_user::{map_process_memory, process_id, query_process_memory, unmap_process_memory};

use super::{check_size, convert};
use crate::address_space::AddressSpace;
use crate::expect_success;

const ERRORS: &[(Error, Error)] = &[
    (svc::OUT_OF_RESOURCE, os::OUT_OF_RESOURCE),
    (
        svc::INVALID_CURRENT_MEMORY,
        os::INVALID_CURRENT_MEMORY_STATE,
    ),
];

/// Panics if the handle is for this process, or for none.
#[track_caller]
fn check_process(process: Handle) {
    let own = expect_success(process_id(Handle::CURRENT_PROCESS));
    assert_ne!(
        expect_success(process_id(process)),
        own,
        "not another process"
    );
}

/// Memory of another process that is mapped in this one until the value is dropped.
///
/// The handle of the process must stay open until then.
#[derive(Debug)]
pub struct ProcessMemory {
    process: Handle,
    process_address: u64,
    address: usize,
    size: usize,
}

impl ProcessMemory {
    /// Maps memory of a process.
    ///
    /// `random` returns a number from zero to its argument. The address in this process depends on
    /// it.
    ///
    /// # Panics
    ///
    /// Panics if the process is this one, if the size is zero or not a multiple of a page, or if the
    /// kernel fails for another reason than a lack of resources or addresses.
    #[doc(alias = "MapProcessMemory")]
    pub fn map(
        process: Handle,
        process_address: u64,
        size: usize,
        random: &mut dyn FnMut(u64) -> u64,
    ) -> Result<Self> {
        check_size(size);
        check_process(process);
        let new = |address| Self {
            process,
            process_address,
            address,
            size,
        };
        let address = AddressSpace::for_mappings(Handle::CURRENT_PROCESS).map_at_random_address(
            size,
            process_address as usize,
            random,
            |address| {
                let address = with_exposed_provenance_mut(address);
                // SAFETY: The kernel only maps memory at a free address.
                let result =
                    unsafe { map_process_memory(address, process, process_address, size as u64) };
                convert(result, ERRORS)
            },
            |address| drop(new(address)),
        )?;
        Ok(new(address))
    }

    /// Returns the mapped memory. The process can access it as well.
    pub fn as_ptr(&self) -> *mut [u8] {
        slice_from_raw_parts_mut(with_exposed_provenance_mut(self.address), self.size)
    }

    /// Returns the mapped memory.
    ///
    /// # Safety
    ///
    /// Nothing else may access the memory in the meantime. That is the case for a process that does
    /// not run yet, if this is its only mapping.
    pub unsafe fn as_mut_slice(&mut self) -> &mut [u8] {
        // SAFETY: It is mapped while `self` exists, and the caller makes sure that it is not in use.
        unsafe { &mut *self.as_ptr() }
    }
}

impl Drop for ProcessMemory {
    #[doc(alias = "UnmapProcessMemory")]
    fn drop(&mut self) {
        let address = with_exposed_provenance_mut(self.address);
        let size = self.size as u64;
        // SAFETY: Whoever got a pointer has to know how long it is valid.
        let result =
            unsafe { unmap_process_memory(address, self.process, self.process_address, size) };
        expect_success(result);
    }
}

/// Sets the permission of memory in another process.
///
/// # Panics
///
/// Panics if the process is this one, or if the kernel fails for another reason than a lack of
/// resources or memory that is in the wrong state.
#[doc(alias = "SetProcessMemoryPermission")]
pub fn set_process_memory_permission(
    process: Handle,
    address: u64,
    size: u64,
    permission: MemoryPermission,
) -> Result {
    check_process(process);
    // SAFETY: It is another process.
    let result =
        unsafe { ams_svc_user::set_process_memory_permission(process, address, size, permission) };
    convert(result, ERRORS)
}

/// A range of addresses in a process.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProcessMemoryRegion {
    pub address: u64,
    pub size: u64,
}

impl ProcessMemoryRegion {
    fn range(self) -> Range<u64> {
        self.address..self.address + self.size
    }
}

/// Maps normal memory of another process as code at a random address of the same process, one region
/// after the other. Returns the address of the first one.
///
/// The process loses access to the regions. `random` returns a number from zero to its argument.
/// Fails with [`os::INVALID_PROCESS_MEMORY`] if a region is not normal memory that the process can
/// write.
///
/// # Panics
///
/// Panics if the process is this one, if there are no regions, or if the kernel fails for a reason
/// that this crate does not know.
#[doc(alias = "MapProcessCodeMemory")]
pub fn map_process_code_memory(
    process: Handle,
    regions: &[ProcessMemoryRegion],
    random: &mut dyn FnMut(u64) -> u64,
) -> Result<u64> {
    check_process(process);
    let total: u64 = regions.iter().map(|region| region.size).sum();
    let address = AddressSpace::for_mappings(process).map_at_random_address(
        total as usize,
        regions[0].address as usize,
        random,
        |address| map_code(process, address as u64, regions),
        |address| expect_success(unmap_code(process, address as u64, regions)),
    )?;
    Ok(address as u64)
}

fn map_code(process: Handle, address: u64, regions: &[ProcessMemoryRegion]) -> Result {
    let mut destination = address;
    for (index, region) in regions.iter().enumerate() {
        // SAFETY: It is another process.
        let result = unsafe {
            ams_svc_user::map_process_code_memory(process, destination, region.address, region.size)
        };
        let result = match result {
            // Either the source or the destination is the problem.
            Err(svc::INVALID_CURRENT_MEMORY) => check_source(process, region.range()),
            result => Ok(result),
        };
        let result = result.and_then(|result| convert(result, ERRORS));
        if let Err(error) = result {
            expect_success(unmap_code(process, address, &regions[..index]));
            return Err(error);
        }
        destination += region.size;
    }
    Ok(())
}

/// Returns the error for a range that the kernel did not want to map as code.
fn check_source(process: Handle, source: Range<u64>) -> Result<Result> {
    let mut address = source.start;
    while address < source.end {
        let (info, _) = expect_success(query_process_memory(process, address));
        if info.state != MemoryState::NORMAL
            || info.permission != MemoryPermission::READ_WRITE
            || info.attribute != MemoryAttribute::empty()
        {
            return Err(os::INVALID_PROCESS_MEMORY);
        }
        address = info.base_address + info.size;
    }
    Ok(Err(svc::INVALID_CURRENT_MEMORY))
}

/// Undoes [`map_process_code_memory`] with the address that it returned and the same regions.
///
/// # Panics
///
/// Panics if the process is this one, or if the kernel fails for another reason than a lack of
/// resources or memory that is in the wrong state.
#[doc(alias = "UnmapProcessCodeMemory")]
pub fn unmap_process_code_memory(
    process: Handle,
    address: u64,
    regions: &[ProcessMemoryRegion],
) -> Result {
    check_process(process);
    unmap_code(process, address, regions)
}

fn unmap_code(process: Handle, address: u64, regions: &[ProcessMemoryRegion]) -> Result {
    let total: u64 = regions.iter().map(|region| region.size).sum();
    let mut end = address + total;
    for region in regions.iter().rev() {
        end -= region.size;
        // SAFETY: The callers have checked that it is another process.
        let result = unsafe {
            ams_svc_user::unmap_process_code_memory(process, end, region.address, region.size)
        };
        convert(result, ERRORS)?;
    }
    Ok(())
}
