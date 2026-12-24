// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Memory of the current process.

use ams_common::TargetFirmware;
use ams_kern::{current, kernel, memory};
use ams_kern_core::address::{PAGE_SIZE, PhysicalAddress, ProcessAddress};
use ams_kern_core::memory::Attribute;
use ams_kern_memory::layout::MAIN_MEMORY_SIZE_MAX;
use ams_kern_memory::layout::region::{Region, RegionType};
use ams_kern_memory::pages::manager::Pool;
use ams_results::{Error, Result, svc};
use ams_svc::{
    Address, HEAP_SIZE_ALIGNMENT, MemoryPermission, MemoryRegionType, MemoryState, Size,
};

/// Checks that `count` values at an address can only be memory of the process.
/// Whether there is memory shows when the kernel uses it.
#[doc(alias = "IsSafeUserPointer")]
pub(super) fn check_array(address: usize, count: usize, size: usize) -> Result {
    let process = current::process();
    let address = ProcessAddress::new(address as u64);
    let is_safe = count
        .checked_mul(size)
        .is_some_and(|size| process.page_table().is_safe_user_pointer(address, size));
    if is_safe {
        Ok(())
    } else {
        Err(svc::INVALID_POINTER)
    }
}

pub(super) fn ensure(condition: bool, error: Error) -> Result {
    if condition { Ok(()) } else { Err(error) }
}

/// Checks that an address is the one of a page.
pub(super) fn page_address(address: u64) -> Result<ProcessAddress> {
    let address = ProcessAddress::new(address);
    ensure(address.is_aligned(PAGE_SIZE), svc::INVALID_ADDRESS)?;
    Ok(address)
}

/// Checks that a size is the one of some pages.
pub(super) fn page_size(size: u64) -> Result<usize> {
    let is_valid = size != 0 && size.is_multiple_of(PAGE_SIZE as u64);
    ensure(is_valid, svc::INVALID_SIZE)?;
    Ok(size as usize)
}

/// Checks that a range ends before the last address.
pub(super) fn check_end(address: ProcessAddress, size: usize, error: Error) -> Result {
    ensure(address.checked_add(size).is_some(), error)
}

/// Checks everything about a range of pages that does not depend on a process.
/// `error` is the one for a range that is too large.
pub(super) fn pages(address: u64, size: u64, error: Error) -> Result<(ProcessAddress, usize)> {
    let address = page_address(address)?;
    let size = page_size(size)?;
    check_end(address, size, error)?;
    Ok((address, size))
}

/// Checks the same for two ranges with one size.
pub(super) fn page_pair(
    to: u64,
    from: u64,
    size: u64,
) -> Result<(ProcessAddress, ProcessAddress, usize)> {
    let to = page_address(to)?;
    let from = page_address(from)?;
    let size = page_size(size)?;
    check_end(to, size, svc::INVALID_CURRENT_MEMORY)?;
    check_end(from, size, svc::INVALID_CURRENT_MEMORY)?;
    Ok((to, from, size))
}

/// Changes the size of the heap and returns where it is.
#[doc(alias = "SetHeapSize")]
pub fn set_heap_size(out_address: &mut Address, size: Size) -> Result {
    let is_valid = size.0.is_multiple_of(HEAP_SIZE_ALIGNMENT) && size.0 < MAIN_MEMORY_SIZE_MAX;
    ensure(is_valid, svc::INVALID_SIZE)?;
    let address = current::process().page_table().set_heap_size(size.0)?;
    *out_address = Address(address.get() as usize);
    Ok(())
}

/// Sets which accesses to memory are allowed.
#[doc(alias = "SetMemoryPermission")]
pub fn set_memory_permission(address: Address, size: Size, permission: MemoryPermission) -> Result {
    let (address, size) = pages(address.0 as u64, size.0 as u64, svc::INVALID_CURRENT_MEMORY)?;
    let allowed = [
        MemoryPermission::NONE,
        MemoryPermission::READ,
        MemoryPermission::READ_WRITE,
    ];
    ensure(
        allowed.contains(&permission),
        svc::INVALID_NEW_MEMORY_PERMISSION,
    )?;
    let process = current::process();
    let table = process.page_table();
    ensure(table.contains(address, size), svc::INVALID_CURRENT_MEMORY)?;
    table.set_memory_permission(address, size, permission)
}

/// Sets whether accesses to memory use the caches, or locks its permission.
#[doc(alias = "SetMemoryAttribute")]
pub fn set_memory_attribute(address: Address, size: Size, mask: u32, attribute: u32) -> Result {
    let (address, size) = pages(address.0 as u64, size.0 as u64, svc::INVALID_CURRENT_MEMORY)?;
    const LOCK: u32 = Attribute::PERMISSION_LOCKED.bits() as u32;
    const SUPPORTED: u32 = Attribute::UNCACHED.bits() as u32 | LOCK;
    // A lock can be set, but not removed.
    let is_valid = mask | attribute == mask
        && mask | attribute | SUPPORTED == SUPPORTED
        && mask & LOCK == attribute & LOCK;
    ensure(is_valid, svc::INVALID_COMBINATION)?;
    let process = current::process();
    let table = process.page_table();
    ensure(table.contains(address, size), svc::INVALID_CURRENT_MEMORY)?;
    let [mask, attribute] = [mask, attribute].map(|bits| Attribute::from_bits_retain(bits as u8));
    table.set_memory_attribute(address, size, mask, attribute)
}

fn check_stack(
    to: Address,
    from: Address,
    size: Size,
) -> Result<(ProcessAddress, ProcessAddress, usize)> {
    let (to, from, size) = page_pair(to.0 as u64, from.0 as u64, size.0 as u64)?;
    let process = current::process();
    let table = process.page_table();
    ensure(table.contains(from, size), svc::INVALID_CURRENT_MEMORY)?;
    ensure(
        table.can_contain(to, size, MemoryState::STACK),
        svc::INVALID_MEMORY_REGION,
    )?;
    Ok((to, from, size))
}

/// Maps memory of the process a second time, as a stack. The first place cannot be
/// used until [`unmap_memory`].
#[doc(alias = "MapMemory")]
pub fn map_memory(to: Address, from: Address, size: Size) -> Result {
    let (to, from, size) = check_stack(to, from, size)?;
    current::process().page_table().map_stack(to, from, size)
}

#[doc(alias = "UnmapMemory")]
pub fn unmap_memory(to: Address, from: Address, size: Size) -> Result {
    let (to, from, size) = check_stack(to, from, size)?;
    current::process().page_table().unmap_stack(to, from, size)
}

/// Checks a range in the region for aliases, where a process with memory for its
/// own page table can have memory without a heap.
fn check_physical_memory(address: Address, size: Size) -> Result<(ProcessAddress, usize)> {
    let (address, size) = pages(address.0 as u64, size.0 as u64, svc::INVALID_MEMORY_REGION)?;
    let process = current::process();
    let (total, _) = process.system_resource_sizes();
    ensure(total > 0, svc::INVALID_STATE)?;
    ensure(
        process.page_table().is_in_alias_region(address, size),
        svc::INVALID_MEMORY_REGION,
    )?;
    Ok((address, size))
}

/// Maps new memory.
#[doc(alias = "MapPhysicalMemory")]
pub fn map_physical_memory(address: Address, size: Size) -> Result {
    let (address, size) = check_physical_memory(address, size)?;
    let process = current::process();
    process.page_table().map_memory(address, size, process.id())
}

/// Gives memory from [`map_physical_memory`] back.
#[doc(alias = "UnmapPhysicalMemory")]
pub fn unmap_physical_memory(address: Address, size: Size) -> Result {
    let (address, size) = check_physical_memory(address, size)?;
    current::process().page_table().unmap_memory(address, size)
}

fn check_unsafe_memory(address: Address, size: Size) -> Result<(ProcessAddress, usize)> {
    let (address, size) = pages(address.0 as u64, size.0 as u64, svc::INVALID_CURRENT_MEMORY)?;
    ensure(
        current::process()
            .page_table()
            .is_in_unsafe_alias_region(address, size),
        svc::INVALID_MEMORY_REGION,
    )?;
    Ok((address, size))
}

/// Maps new memory from the pool of the application, up to the limit that
/// [`set_unsafe_limit`] sets.
#[doc(alias = "MapPhysicalMemoryUnsafe")]
pub fn map_physical_memory_unsafe(address: Address, size: Size) -> Result {
    let (address, size) = check_unsafe_memory(address, size)?;
    let process = current::process();
    ensure(
        process.pool() != Pool::Application,
        svc::INVALID_MEMORY_POOL,
    )?;
    process.page_table().map_unsafe_memory(address, size)
}

#[doc(alias = "UnmapPhysicalMemoryUnsafe")]
pub fn unmap_physical_memory_unsafe(address: Address, size: Size) -> Result {
    let (address, size) = check_unsafe_memory(address, size)?;
    current::process()
        .page_table()
        .unmap_unsafe_memory(address, size)
}

/// Sets how much memory [`map_physical_memory_unsafe`] can take.
#[doc(alias = "SetUnsafeLimit")]
pub fn set_unsafe_limit(limit: Size) -> Result {
    ensure(limit.0.is_multiple_of(PAGE_SIZE), svc::INVALID_SIZE)?;
    let memory = memory::get();
    ensure(
        limit.0 <= memory.manager().pool_size(Pool::Application),
        svc::OUT_OF_RANGE,
    )?;
    memory.unsafe_memory().set_limit(limit.0)
}

fn check_insecure_memory(address: Address, size: Size) -> Result<(ProcessAddress, usize)> {
    let size = page_size(size.0 as u64)?;
    let address = page_address(address.0 as u64)?;
    check_end(address, size, svc::INVALID_CURRENT_MEMORY)?;
    ensure(
        current::process()
            .page_table()
            .can_contain(address, size, MemoryState::INSECURE),
        svc::INVALID_MEMORY_REGION,
    )?;
    Ok((address, size))
}

/// Maps new memory that devices can reach without the kernel.
#[doc(alias = "MapInsecurePhysicalMemory")]
pub fn map_insecure_physical_memory(address: Address, size: Size) -> Result {
    let (address, size) = check_insecure_memory(address, size)?;
    current::process()
        .page_table()
        .map_insecure_memory(address, size)
}

#[doc(alias = "UnmapInsecurePhysicalMemory")]
pub fn unmap_insecure_physical_memory(address: Address, size: Size) -> Result {
    let (address, size) = check_insecure_memory(address, size)?;
    current::process()
        .page_table()
        .unmap_insecure_memory(address, size)
}

/// The physical memory behind an address, for one of the ABIs.
pub trait PhysicalMemory {
    fn new(info: ams_svc::lp64::PhysicalMemoryInfo) -> Self;
}

impl PhysicalMemory for ams_svc::lp64::PhysicalMemoryInfo {
    fn new(info: ams_svc::lp64::PhysicalMemoryInfo) -> Self {
        info
    }
}

impl PhysicalMemory for ams_svc::ilp32::PhysicalMemoryInfo {
    fn new(info: ams_svc::lp64::PhysicalMemoryInfo) -> Self {
        Self {
            physical_address: info.physical_address,
            virtual_address: info.virtual_address as u32,
            size: info.size as u32,
        }
    }
}

/// Returns the physical memory behind an address.
#[doc(alias = "QueryPhysicalAddress")]
pub fn query_physical_address<T: PhysicalMemory>(out_info: &mut T, address: Address) -> Result {
    let process = current::process();
    let table = process.page_table();
    let address = ProcessAddress::new(address.0 as u64);
    ensure(table.contains(address, 1), svc::INVALID_CURRENT_MEMORY)?;
    *out_info = T::new(table.query_physical_address(address)?);
    Ok(())
}

/// Finds the physical memory with a type.
pub(super) fn physical_region(region_type: RegionType) -> Option<&'static Region> {
    let regions = &memory::get().layout().physical_regions;
    regions.derived_from(region_type).next()
}

/// Returns where a device or other memory from the capabilities of the process is
/// mapped. Without an aligned address, this is about a kind of memory instead.
#[doc(alias = "QueryMemoryMapping")]
pub fn query_memory_mapping(
    out_address: &mut Address,
    out_size: &mut Size,
    physical: u64,
    size: Size,
) -> Result {
    let process = current::process();
    let table = process.page_table();
    let query = |physical: u64, size: usize| {
        ensure(size > 0, svc::INVALID_SIZE)?;
        let start = PhysicalAddress::new(physical);
        ensure(start.checked_add(size).is_some(), svc::NOT_FOUND)?;
        match table.query_io_mapping(start, size) {
            Err(svc::NOT_FOUND) => table.query_static_mapping(start, size),
            result => result,
        }
    };
    let offset = physical % PAGE_SIZE as u64;
    let (address, size) = if offset == 0 {
        (query(physical, size.0)?, size.0)
    } else if physical >= PAGE_SIZE as u64 {
        let can_be_unaligned = kernel::target_firmware() < TargetFirmware::V8_0_0;
        ensure(can_be_unaligned, svc::NOT_FOUND)?;
        let size = size.0.wrapping_add(offset as usize);
        (query(physical - offset, size)? + offset as usize, size)
    } else {
        let region_type = match MemoryRegionType(physical as u32) {
            MemoryRegionType::KERNEL_TRACE_BUFFER => RegionType::KERNEL_TRACE_BUFFER,
            MemoryRegionType::ON_MEMORY_BOOT_IMAGE => RegionType::ON_MEMORY_BOOT_IMAGE,
            MemoryRegionType::DTB => RegionType::DEVICE_TREE,
            _ => return Err(svc::NOT_FOUND),
        };
        let region = physical_region(region_type).ok_or(svc::NOT_FOUND)?;
        let start = PhysicalAddress::new(region.start);
        let size = region.size();
        (table.query_static_mapping(start, size)?, size)
    };
    *out_address = Address(address.get() as usize);
    *out_size = Size(size);
    Ok(())
}

/// The same for firmware before 10.0.0, where a process does not get the size.
#[doc(alias = "LegacyQueryIoMapping")]
pub fn legacy_query_io_mapping(out_address: &mut Address, physical: u64, size: Size) -> Result {
    query_memory_mapping(out_address, &mut Size(0), physical, size)
}
