// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Memory of processes for devices.

use ams_kern::current;
use ams_kern::device_space::DeviceSpace;
use ams_kern::object::KernelObject;
use ams_kern::process::Process;
use ams_kern_base::slab::KRef;
use ams_kern_core::address::{PAGE_SIZE, ProcessAddress};
use ams_results::{Result, svc};
use ams_svc::{DeviceName, Handle, MapDeviceAddressSpaceOption, MemoryPermission, Size};

use super::memory::{check_end, ensure, page_address, page_size};
use super::object;

const PERMISSIONS: [MemoryPermission; 3] = [
    MemoryPermission::READ,
    MemoryPermission::WRITE,
    MemoryPermission::READ_WRITE,
];

/// The size of the largest block that one entry of a device can have.
#[doc(alias = "DeviceAddressSpaceAlignMask")]
const BLOCK_SIZE: u64 = 4 << 20;

#[doc(alias = "CreateDeviceAddressSpace")]
pub fn create_device_address_space(out_handle: &mut Handle, start: u64, size: u64) -> Result {
    let is_page = |value: u64| value.is_multiple_of(PAGE_SIZE as u64);
    let has_end = size != 0 && start.checked_add(size).is_some();
    let is_valid = is_page(start) && is_page(size) && has_end;
    ensure(is_valid, svc::INVALID_MEMORY_REGION)?;
    let space = DeviceSpace::create(start, size)?;
    *out_handle = current::process().add_handle(KernelObject::DeviceSpace(space))?;
    Ok(())
}

/// Lets a device use the memory in an address space.
#[doc(alias = "AttachDeviceAddressSpace")]
pub fn attach_device_address_space(device: DeviceName, space: Handle) -> Result {
    let space: KRef<DeviceSpace> = object(space)?;
    space.attach(device)
}

#[doc(alias = "DetachDeviceAddressSpace")]
pub fn detach_device_address_space(device: DeviceName, space: Handle) -> Result {
    let space: KRef<DeviceSpace> = object(space)?;
    space.detach(device)
}

/// Checks a range of a process and the addresses that a device has for it.
fn check_ranges(address: u64, size: Size, device_address: u64) -> Result<(ProcessAddress, usize)> {
    let address = page_address(address)?;
    page_address(device_address)?;
    let size = page_size(size.0 as u64)?;
    check_end(address, size, svc::INVALID_CURRENT_MEMORY)?;
    let has_end = device_address.checked_add(size as u64).is_some();
    ensure(has_end, svc::INVALID_MEMORY_REGION)?;
    Ok((address, size))
}

/// Returns an address space, and a process that has a range.
fn objects(
    space: Handle,
    process: Handle,
    address: ProcessAddress,
    size: usize,
) -> Result<(KRef<DeviceSpace>, KRef<Process>)> {
    let space = object(space)?;
    let process: KRef<Process> = object(process)?;
    let contains = process.page_table().contains(address, size);
    ensure(contains, svc::INVALID_CURRENT_MEMORY)?;
    Ok((space, process))
}

fn map(
    space: Handle,
    process: Handle,
    address: u64,
    size: Size,
    device_address: u64,
    option: u32,
    is_aligned: bool,
) -> Result {
    let option = MapDeviceAddressSpaceOption::from_bits(option);
    let (address, size) = check_ranges(address, size, device_address)?;
    let is_valid = PERMISSIONS.contains(&option.permission());
    ensure(is_valid, svc::INVALID_NEW_MEMORY_PERMISSION)?;
    ensure(option.reserved() == 0, svc::INVALID_ENUM_VALUE)?;
    let (space, process) = objects(space, process, address, size)?;
    let table = process.page_table();
    space.map(table, address, size, device_address, option, is_aligned)
}

/// Gives memory of a process to devices, with one entry for each page.
#[doc(alias = "MapDeviceAddressSpaceByForce")]
pub fn map_device_address_space_by_force(
    space: Handle,
    process: Handle,
    address: u64,
    size: Size,
    device_address: u64,
    option: u32,
) -> Result {
    map(space, process, address, size, device_address, option, false)
}

/// Gives memory of a process to devices. Both addresses must have the same place in
/// a block, so that large blocks need only one entry.
#[doc(alias = "MapDeviceAddressSpaceAligned")]
pub fn map_device_address_space_aligned(
    space: Handle,
    process: Handle,
    address: u64,
    size: Size,
    device_address: u64,
    option: u32,
) -> Result {
    let is_same = (address ^ device_address).is_multiple_of(BLOCK_SIZE);
    ensure(is_same, svc::INVALID_ADDRESS)?;
    map(space, process, address, size, device_address, option, true)
}

#[doc(alias = "UnmapDeviceAddressSpace")]
pub fn unmap_device_address_space(
    space: Handle,
    process: Handle,
    address: u64,
    size: Size,
    device_address: u64,
) -> Result {
    let (address, size) = check_ranges(address, size, device_address)?;
    let (space, process) = objects(space, process, address, size)?;
    space.unmap(process.page_table(), address, size, device_address)
}
