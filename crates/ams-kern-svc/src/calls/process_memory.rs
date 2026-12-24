// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Memory of other processes.

use ams_kern::debug::Debug;
use ams_kern::process::Process;
use ams_kern::{current, memory};
use ams_kern_arch::user::{Access, WriteUser};
use ams_kern_base::cache;
use ams_kern_base::slab::KRef;
use ams_kern_core::address::{PAGE_SIZE, ProcessAddress, VirtualAddress};
use ams_kern_core::memory::{Permission, State};
use ams_kern_memory::tables::Expected;
use ams_results::{Result, svc};
use ams_svc::{
    Address, Handle, MemoryInfo, MemoryPermission, MemoryState, PageInfo, Size, UserPointerMut,
};

use super::debug::check_can_look;
use super::memory::{check_array, ensure, page_pair, pages};
use super::object;

/// Returns the memory block at an address of a process.
fn query(out_memory_info: UserPointerMut<MemoryInfo>, process: &Process, address: u64) -> Result {
    let info = process.page_table().query(ProcessAddress::new(address))?;
    out_memory_info.write(&info.user_info())
}

/// Returns the memory block at an address of a process. Nothing uses the flags of
/// the page yet, so they are zero.
#[doc(alias = "QueryProcessMemory")]
pub fn query_process_memory(
    out_memory_info: UserPointerMut<MemoryInfo>,
    _out_page_info: &mut PageInfo,
    process: Handle,
    address: u64,
) -> Result {
    check_array(out_memory_info.address(), 1, size_of::<MemoryInfo>())?;
    let process: KRef<Process> = object(process)?;
    query(out_memory_info, &process, address)
}

/// Returns the memory block at an address of the current process.
#[doc(alias = "QueryMemory")]
pub fn query_memory(
    out_memory_info: UserPointerMut<MemoryInfo>,
    out_page_info: &mut PageInfo,
    address: Address,
) -> Result {
    let process = Handle::CURRENT_PROCESS;
    query_process_memory(out_memory_info, out_page_info, process, address.0 as u64)
}

/// Returns the memory block at an address of the process of a debugger.
#[doc(alias = "QueryDebugProcessMemory")]
pub fn query_debug_process_memory(
    out_memory_info: UserPointerMut<MemoryInfo>,
    _out_page_info: &mut PageInfo,
    debug: Handle,
    address: Address,
) -> Result {
    check_array(out_memory_info.address(), 1, size_of::<MemoryInfo>())?;
    check_can_look()?;
    let debug: KRef<Debug> = object(debug)?;
    let info = debug.query_memory(ProcessAddress::new(address.0 as u64))?;
    out_memory_info.write(&info.user_info())
}

/// Sets which accesses to memory of a process are allowed. Memory for code can
/// become code or data with this.
#[doc(alias = "SetProcessMemoryPermission")]
pub fn set_process_memory_permission(
    process: Handle,
    address: u64,
    size: u64,
    permission: MemoryPermission,
) -> Result {
    let (address, size) = pages(address, size, svc::INVALID_CURRENT_MEMORY)?;
    let allowed = [
        MemoryPermission::NONE,
        MemoryPermission::READ,
        MemoryPermission::READ_WRITE,
        MemoryPermission::READ_EXECUTE,
        MemoryPermission::EXECUTE,
    ];
    ensure(
        allowed.contains(&permission),
        svc::INVALID_NEW_MEMORY_PERMISSION,
    )?;
    let process: KRef<Process> = object(process)?;
    let table = process.page_table();
    ensure(table.contains(address, size), svc::INVALID_CURRENT_MEMORY)?;
    table.set_process_memory_permission(address, size, permission)
}

/// Two ranges of the same size, one of them in another process.
struct Shared {
    to: ProcessAddress,
    from: ProcessAddress,
    size: usize,
    owner: KRef<Process>,
}

impl Shared {
    fn check(to: Address, owner: Handle, from: u64, size: Size) -> Result<Self> {
        let (to, from, size) = page_pair(to.0 as u64, from, size.0 as u64)?;
        let process = current::process();
        let owner: KRef<Process> = process.get_without_pseudo_handle(owner)?;
        ensure(
            owner.page_table().contains(from, size),
            svc::INVALID_CURRENT_MEMORY,
        )?;
        ensure(
            process
                .page_table()
                .can_contain(to, size, MemoryState::SHARED_CODE),
            svc::INVALID_MEMORY_REGION,
        )?;
        Ok(Self {
            to,
            from,
            size,
            owner,
        })
    }
}

/// Maps memory of another process into the current one.
#[doc(alias = "MapProcessMemory")]
pub fn map_process_memory(to: Address, process: Handle, from: u64, size: Size) -> Result {
    let Shared {
        to,
        from,
        size,
        owner,
    } = Shared::check(to, process, from, size)?;
    let expected = Expected::flags(State::CAN_MAP_PROCESS).no_attributes();
    let pages = owner
        .page_table()
        .open_group(from, size / PAGE_SIZE, &expected)?;
    current::process().page_table().map_group(
        to,
        pages.group(),
        State::SHARED_CODE,
        Permission::USER_READ_WRITE,
    )
}

#[doc(alias = "UnmapProcessMemory")]
pub fn unmap_process_memory(to: Address, process: Handle, from: u64, size: Size) -> Result {
    let Shared {
        to,
        from,
        size,
        owner,
    } = Shared::check(to, process, from, size)?;
    current::process()
        .page_table()
        .unmap_process_memory(to, size, owner.page_table(), from)
}

/// Checks two ranges of the same process, where the first one is for code.
fn check_code(
    process: Handle,
    to: u64,
    from: u64,
    size: u64,
) -> Result<(KRef<Process>, ProcessAddress, ProcessAddress, usize)> {
    let (to, from, size) = page_pair(to, from, size)?;
    let process: KRef<Process> = current::process().get_without_pseudo_handle(process)?;
    let table = process.page_table();
    ensure(table.contains(from, size), svc::INVALID_CURRENT_MEMORY)?;
    ensure(
        table.can_contain(to, size, MemoryState::ALIAS_CODE),
        svc::INVALID_MEMORY_REGION,
    )?;
    Ok((process, to, from, size))
}

/// Maps memory of a process a second time, for a library that is loaded into it.
#[doc(alias = "MapProcessCodeMemory")]
pub fn map_process_code_memory(process: Handle, to: u64, from: u64, size: u64) -> Result {
    let (process, to, from, size) = check_code(process, to, from, size)?;
    process.page_table().map_code(to, from, size)
}

#[doc(alias = "UnmapProcessCodeMemory")]
pub fn unmap_process_code_memory(process: Handle, to: u64, from: u64, size: u64) -> Result {
    let (process, to, from, size) = check_code(process, to, from, size)?;
    process.page_table().unmap_code(to, from, size)
}

/// Applies an operation to the caches for memory of any process.
fn maintain_cache(
    process: Handle,
    address: u64,
    size: u64,
    in_current: fn(ProcessAddress, usize) -> Access<()>,
    in_kernel: fn(VirtualAddress, usize),
) -> Result {
    ensure(size > 0, svc::INVALID_SIZE)?;
    let process: KRef<Process> = object(process)?;
    let table = process.page_table();
    let (mut address, mut size) = (ProcessAddress::new(address), size as usize);
    ensure(table.contains(address, size), svc::INVALID_CURRENT_MEMORY)?;
    if process.is(&current::process()) {
        return in_current(address, size).map_err(|_| svc::INVALID_CURRENT_MEMORY);
    }
    let linear = memory::get().linear();
    while size > 0 {
        let offset = address.offset_in(PAGE_SIZE);
        let range = table.open_range_for_cache(
            address - offset,
            (offset + size).next_multiple_of(PAGE_SIZE),
        )?;
        let part = size.min(range.size() - offset);
        in_kernel(linear.virtual_address(range.start()) + offset, part);
        address += part;
        size -= part;
    }
    Ok(())
}

/// Forgets what the caches have for memory of a process.
#[doc(alias = "InvalidateProcessDataCache")]
pub fn invalidate_process_data_cache(process: Handle, address: u64, size: u64) -> Result {
    ensure(size > 0, svc::INVALID_SIZE)?;
    let process: KRef<Process> = object(process)?;
    let table = process.page_table();
    let (address, size) = (ProcessAddress::new(address), size as usize);
    if process.is(&current::process()) {
        table.invalidate_current_cache(address, size)
    } else {
        table.invalidate_cache(address, size)
    }
}

/// Writes memory of a process in the caches back.
#[doc(alias = "StoreProcessDataCache")]
pub fn store_process_data_cache(process: Handle, address: u64, size: u64) -> Result {
    maintain_cache(process, address, size, cache::store_process, cache::store)
}

/// Writes memory of a process in the caches back and forgets it.
#[doc(alias = "FlushProcessDataCache")]
pub fn flush_process_data_cache(process: Handle, address: u64, size: u64) -> Result {
    maintain_cache(process, address, size, cache::flush_process, cache::flush)
}
