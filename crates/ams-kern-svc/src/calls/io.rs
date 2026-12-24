// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Parts of devices for other processes.

use ams_kern::current;
use ams_kern::io::{IoPool, IoRegion};
use ams_kern::object::KernelObject;
use ams_kern_base::slab::KRef;
use ams_kern_core::address::{PAGE_SIZE, PhysicalAddress, ProcessAddress};
use ams_results::{Result, svc};
use ams_svc::{Address, Handle, IoPoolType, MemoryMapping, MemoryPermission, MemoryState, Size};

use super::lent_memory::check_region;
use super::memory::{check_end, ensure, page_address, page_size};
use super::object;

const PERMISSIONS: [MemoryPermission; 2] = [MemoryPermission::READ, MemoryPermission::READ_WRITE];
const MAPPINGS: [MemoryMapping; 3] = [
    MemoryMapping::IO_REGISTER,
    MemoryMapping::UNCACHED,
    MemoryMapping::MEMORY,
];

/// Takes a range of devices to create regions of it.
#[doc(alias = "CreateIoPool")]
pub fn create_io_pool(out_handle: &mut Handle, pool_type: IoPoolType) -> Result {
    let pool = IoPool::new(pool_type)?;
    *out_handle = current::process().add_handle(KernelObject::IoPool(pool))?;
    Ok(())
}

/// Creates an object for a part of a pool, which another process can map.
#[doc(alias = "CreateIoRegion")]
pub fn create_io_region(
    out_handle: &mut Handle,
    pool: Handle,
    physical: u64,
    size: Size,
    mapping: MemoryMapping,
    permission: MemoryPermission,
) -> Result {
    let size = page_size(size.0 as u64)?;
    let physical = PhysicalAddress::new(physical);
    ensure(physical.is_aligned(PAGE_SIZE), svc::INVALID_ADDRESS)?;
    let has_end = physical.checked_add(size).is_some();
    ensure(has_end, svc::INVALID_MEMORY_REGION)?;
    ensure(MAPPINGS.contains(&mapping), svc::INVALID_ENUM_VALUE)?;
    ensure(PERMISSIONS.contains(&permission), svc::INVALID_ENUM_VALUE)?;
    let pool: KRef<IoPool> = object(pool)?;
    let region = IoRegion::new(&pool, physical, size, mapping, permission)?;
    *out_handle = current::process().add_handle(KernelObject::IoRegion(region))?;
    Ok(())
}

/// Checks a range for the mapping of a region.
fn check_range(address: Address, size: Size) -> Result<(ProcessAddress, usize)> {
    let size = page_size(size.0 as u64)?;
    let address = page_address(address.0 as u64)?;
    check_end(address, size, svc::INVALID_CURRENT_MEMORY)?;
    let process = current::process();
    check_region(process.page_table(), address, size, MemoryState::IO)?;
    Ok((address, size))
}

#[doc(alias = "MapIoRegion")]
pub fn map_io_region(
    region: Handle,
    address: Address,
    size: Size,
    permission: MemoryPermission,
) -> Result {
    let (address, size) = check_range(address, size)?;
    let is_valid = PERMISSIONS.contains(&permission);
    ensure(is_valid, svc::INVALID_NEW_MEMORY_PERMISSION)?;
    let region: KRef<IoRegion> = object(region)?;
    IoRegion::map(&region, address, size, permission)
}

#[doc(alias = "UnmapIoRegion")]
pub fn unmap_io_region(region: Handle, address: Address, size: Size) -> Result {
    let (address, size) = check_range(address, size)?;
    let region: KRef<IoRegion> = object(region)?;
    IoRegion::unmap(&region, address, size)
}
