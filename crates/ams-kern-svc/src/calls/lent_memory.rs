// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Memory that processes give to each other.

use ams_kern::lent_memory::{CodeMemory, TransferMemory};
use ams_kern::object::KernelObject;
use ams_kern::{current, memory};
use ams_kern_base::slab::KRef;
use ams_kern_core::address::ProcessAddress;
use ams_kern_memory::layout::MAIN_MEMORY_SIZE_MAX;
use ams_kern_memory::shared::{Creator, SharedMemory};
use ams_kern_memory::tables::Table;
use ams_results::{Error, Result, svc};
use ams_svc::{Address, CodeMemoryOperation, Handle, MemoryPermission, MemoryState, Size};

use super::memory::{ensure, page_size, pages};
use super::object;

/// Checks that memory with a state can be at a place.
pub(super) fn check_region(
    table: &Table,
    address: ProcessAddress,
    size: usize,
    state: MemoryState,
) -> Result {
    let can_contain = table.can_contain(address, size, state);
    ensure(can_contain, svc::INVALID_MEMORY_REGION)
}

/// Checks that a permission is one of those that make sense.
fn check_permission(
    permission: MemoryPermission,
    allowed: &[MemoryPermission],
    error: Error,
) -> Result {
    ensure(allowed.contains(&permission), error)
}

const SHARED: [MemoryPermission; 2] = [MemoryPermission::READ, MemoryPermission::READ_WRITE];
const SHARED_WITH_OTHERS: [MemoryPermission; 3] = [
    MemoryPermission::READ,
    MemoryPermission::READ_WRITE,
    MemoryPermission::DONT_CARE,
];
const TRANSFERRED: [MemoryPermission; 3] = [
    MemoryPermission::NONE,
    MemoryPermission::READ,
    MemoryPermission::READ_WRITE,
];

/// Creates memory that several processes can map.
#[doc(alias = "CreateSharedMemory")]
pub fn create_shared_memory(
    out_handle: &mut Handle,
    size: Size,
    owner_permission: MemoryPermission,
    other_permission: MemoryPermission,
) -> Result {
    ensure(size.0 < MAIN_MEMORY_SIZE_MAX, svc::INVALID_SIZE)?;
    let size = page_size(size.0 as u64)?;
    let error = svc::INVALID_NEW_MEMORY_PERMISSION;
    check_permission(owner_permission, &SHARED, error)?;
    check_permission(other_permission, &SHARED_WITH_OTHERS, error)?;
    let process = current::process();
    let creator = Creator {
        process_id: process.id(),
        limit: process.resource_limit(),
        placement: process.pool().into(),
    };
    let memory = SharedMemory::create(
        memory::get(),
        &creator,
        size,
        owner_permission,
        other_permission,
    )?;
    *out_handle = process.add_handle(KernelObject::SharedMemory(memory))?;
    Ok(())
}

#[doc(alias = "MapSharedMemory")]
pub fn map_shared_memory(
    handle: Handle,
    address: Address,
    size: Size,
    permission: MemoryPermission,
) -> Result {
    let (address, size) = own_pages(address, size)?;
    check_permission(permission, &SHARED, svc::INVALID_NEW_MEMORY_PERMISSION)?;
    let memory: KRef<SharedMemory> = object(handle)?;
    let process = current::process();
    check_region(process.page_table(), address, size, MemoryState::SHARED)?;
    process.map_shared_memory(&memory, address, size, permission)
}

#[doc(alias = "UnmapSharedMemory")]
pub fn unmap_shared_memory(handle: Handle, address: Address, size: Size) -> Result {
    let (address, size) = own_pages(address, size)?;
    let memory: KRef<SharedMemory> = object(handle)?;
    let process = current::process();
    check_region(process.page_table(), address, size, MemoryState::SHARED)?;
    process.unmap_shared_memory(&memory, address, size)
}

/// Creates an object for memory of the process that another one can use. The
/// process itself only keeps `permission` until the object is gone.
#[doc(alias = "CreateTransferMemory")]
pub fn create_transfer_memory(
    out_handle: &mut Handle,
    address: Address,
    size: Size,
    permission: MemoryPermission,
) -> Result {
    let (address, size) = own_pages(address, size)?;
    let error = svc::INVALID_NEW_MEMORY_PERMISSION;
    check_permission(permission, &TRANSFERRED, error)?;
    let memory = TransferMemory::create(address, size, permission)?;
    *out_handle = current::process().add_handle(KernelObject::TransferMemory(memory))?;
    Ok(())
}

#[doc(alias = "MapTransferMemory")]
pub fn map_transfer_memory(
    handle: Handle,
    address: Address,
    size: Size,
    permission: MemoryPermission,
) -> Result {
    let (address, size) = own_pages(address, size)?;
    check_permission(permission, &TRANSFERRED, svc::INVALID_STATE)?;
    let memory: KRef<TransferMemory> = object(handle)?;
    let process = current::process();
    let table = process.page_table();
    check_region(table, address, size, MemoryState::TRANSFERED)?;
    memory.pages().map(table, address, size, permission)
}

#[doc(alias = "UnmapTransferMemory")]
pub fn unmap_transfer_memory(handle: Handle, address: Address, size: Size) -> Result {
    let (address, size) = own_pages(address, size)?;
    let memory: KRef<TransferMemory> = object(handle)?;
    let process = current::process();
    let table = process.page_table();
    check_region(table, address, size, MemoryState::TRANSFERED)?;
    memory.pages().unmap(table, address, size)
}

/// Creates an object for memory of the process that another one can write code to.
#[doc(alias = "CreateCodeMemory")]
pub fn create_code_memory(out_handle: &mut Handle, address: Address, size: Size) -> Result {
    let (address, size) = own_pages(address, size)?;
    let memory = CodeMemory::create(address, size)?;
    *out_handle = current::process().add_handle(KernelObject::CodeMemory(memory))?;
    Ok(())
}

/// Maps code memory for the current process or for its owner, or ends that.
#[doc(alias = "ControlCodeMemory")]
pub fn control_code_memory(
    handle: Handle,
    operation: CodeMemoryOperation,
    address: u64,
    size: u64,
    permission: MemoryPermission,
) -> Result {
    let (address, size) = pages(address, size, svc::INVALID_CURRENT_MEMORY)?;
    let memory: KRef<CodeMemory> = object(handle)?;
    let current = current::process();
    let (current, owner) = (current.page_table(), memory.owner().page_table());
    let pages = memory.pages();
    let check = |table, state, allowed: &[_]| {
        check_region(table, address, size, state)?;
        check_permission(permission, allowed, svc::INVALID_NEW_MEMORY_PERMISSION)
    };
    match operation {
        CodeMemoryOperation::MAP => {
            check(
                current,
                MemoryState::CODE_OUT,
                &[MemoryPermission::READ_WRITE],
            )?;
            pages.map(current, address, size)
        }
        CodeMemoryOperation::UNMAP => {
            check(current, MemoryState::CODE_OUT, &[MemoryPermission::NONE])?;
            pages.unmap(current, address, size)
        }
        CodeMemoryOperation::MAP_TO_OWNER => {
            let allowed = [MemoryPermission::READ, MemoryPermission::READ_EXECUTE];
            check(owner, MemoryState::GENERATED_CODE, &allowed)?;
            let is_executable = permission == MemoryPermission::READ_EXECUTE;
            pages.map_for_owner(owner, address, size, is_executable)
        }
        CodeMemoryOperation::UNMAP_FROM_OWNER => {
            check(
                owner,
                MemoryState::GENERATED_CODE,
                &[MemoryPermission::NONE],
            )?;
            pages.unmap_from_owner(owner, address, size)
        }
        _ => Err(svc::INVALID_ENUM_VALUE),
    }
}

/// Checks everything about a range of the current process that does not depend on
/// it.
fn own_pages(address: Address, size: Size) -> Result<(ProcessAddress, usize)> {
    let error = svc::INVALID_CURRENT_MEMORY;
    pages(address.0 as u64, size.0 as u64, error)
}
