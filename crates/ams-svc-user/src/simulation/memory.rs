// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The address space of the simulated process, and memory that it can map.

use core::alloc::Layout;
use core::ops::Range;
use core::ptr::NonNull;
use std::collections::BTreeMap;
use std::fs::File;

use ams_results::{Result, svc};
use ams_svc::{
    HEAP_SIZE_ALIGNMENT, Handle, InfoType, MemoryAttribute, MemoryInfo, MemoryPermission,
    MemoryState,
};

use super::host::{self, AddressSpace};
use super::kernel::{Kernel, Object};

pub const PAGE_SIZE: usize = 0x1000;

/// Zeroed memory of the host that is only used through pointers.
pub struct Allocation {
    memory: NonNull<u8>,
    layout: Layout,
}

// SAFETY: It is only an address here.
unsafe impl Send for Allocation {}

impl Allocation {
    pub fn new(size: usize, align: usize) -> Self {
        assert_ne!(size, 0);
        let layout = Layout::from_size_align(size, align).expect("a valid layout");
        // SAFETY: The layout is not empty.
        let memory = unsafe { std::alloc::alloc_zeroed(layout) };
        let memory = NonNull::new(memory).expect("the host has no memory");
        Self { memory, layout }
    }

    pub fn as_slice(&self) -> *const [u8] {
        core::ptr::slice_from_raw_parts(self.memory.as_ptr(), self.layout.size())
    }
}

impl Drop for Allocation {
    fn drop(&mut self) {
        // SAFETY: It is from the same allocator. What uses the memory in the simulation has to stop
        // before the kernel drops it.
        unsafe { std::alloc::dealloc(self.memory.as_ptr(), self.layout) };
    }
}

/// Address space with memory that the host reserves on first use.
#[derive(Default)]
struct Region(Option<AddressSpace>);

impl Region {
    const SIZE: usize = 0x1000_0000;

    fn space(&mut self) -> &AddressSpace {
        let new = || AddressSpace::with_memory(Self::SIZE, HEAP_SIZE_ALIGNMENT);
        self.0.get_or_insert_with(new)
    }

    fn address(&mut self) -> usize {
        self.space().region().start
    }

    fn contains(&self, address: usize) -> bool {
        let space = self.0.as_ref();
        space.is_some_and(|space| space.region().contains(&address))
    }
}

/// The size of the region for mappings.
const MAPPINGS_SIZE: usize = 0x4000_0000;

#[derive(Clone, Copy, PartialEq)]
struct Page {
    state: MemoryState,
    permission: MemoryPermission,
    attribute: MemoryAttribute,
}

#[derive(Default)]
pub struct Memory {
    heap: Region,
    heap_size: usize,
    alias: Region,
    /// Where everything is mapped that has no region of its own.
    mappings: Option<AddressSpace>,
    pages: BTreeMap<usize, Page>,
}

const NORMAL: Page = Page {
    state: MemoryState::NORMAL,
    permission: MemoryPermission::READ_WRITE,
    attribute: MemoryAttribute::empty(),
};

const FREE: Page = Page {
    state: MemoryState::FREE,
    permission: MemoryPermission::NONE,
    attribute: MemoryAttribute::empty(),
};

fn pages(address: usize, size: usize) -> impl Iterator<Item = usize> + Clone {
    (address..address + size).step_by(PAGE_SIZE)
}

pub fn check(address: usize, size: usize) -> Result {
    if !address.is_multiple_of(PAGE_SIZE) {
        Err(svc::INVALID_ADDRESS)
    } else if size == 0 || !size.is_multiple_of(PAGE_SIZE) {
        Err(svc::INVALID_SIZE)
    } else {
        Ok(())
    }
}

impl Memory {
    pub fn set_heap_size(&mut self, size: usize) -> Result<*mut u8> {
        if !size.is_multiple_of(HEAP_SIZE_ALIGNMENT) {
            return Err(svc::INVALID_SIZE);
        }
        if size > Region::SIZE {
            return Err(svc::OUT_OF_MEMORY);
        }
        let start = self.heap.address();
        for page in pages(start, self.heap_size.max(size)) {
            if page >= start + size {
                self.pages.remove(&page);
            } else if page >= start + self.heap_size {
                self.pages.insert(page, NORMAL);
            }
        }
        self.heap_size = size;
        Ok(self.heap.space().start())
    }

    pub fn map_alias(&mut self, address: usize, size: usize) -> Result {
        check(address, size)?;
        if !self.alias.contains(address) || !self.alias.contains(address + size - 1) {
            return Err(svc::INVALID_MEMORY_REGION);
        }
        for page in pages(address, size) {
            self.pages.entry(page).or_insert(NORMAL);
        }
        Ok(())
    }

    pub fn unmap_alias(&mut self, address: usize, size: usize) -> Result {
        check(address, size)?;
        if !self.alias.contains(address) || !self.alias.contains(address + size - 1) {
            return Err(svc::INVALID_MEMORY_REGION);
        }
        for page in pages(address, size) {
            self.pages.remove(&page);
        }
        Ok(())
    }

    pub fn set_permission(
        &mut self,
        address: usize,
        size: usize,
        permission: MemoryPermission,
    ) -> Result {
        self.change(address, size, |page| page.permission = permission)
    }

    pub fn set_attribute(
        &mut self,
        address: usize,
        size: usize,
        mask: MemoryAttribute,
        value: MemoryAttribute,
    ) -> Result {
        self.change(address, size, |page| {
            page.attribute = (page.attribute - mask) | (value & mask);
        })
    }

    fn change(&mut self, address: usize, size: usize, change: impl Fn(&mut Page)) -> Result {
        check(address, size)?;
        // Memory of the host program itself is not tracked.
        if !self.heap.contains(address) && !self.alias.contains(address) {
            return Ok(());
        }
        if !pages(address, size).all(|page| self.pages.contains_key(&page)) {
            return Err(svc::INVALID_CURRENT_MEMORY);
        }
        for page in pages(address, size) {
            change(self.pages.get_mut(&page).unwrap());
        }
        Ok(())
    }

    fn mappings(&mut self) -> &mut AddressSpace {
        let new = || AddressSpace::without_memory(MAPPINGS_SIZE, HEAP_SIZE_ALIGNMENT);
        self.mappings.get_or_insert_with(new)
    }

    fn check_mapping(&mut self, address: usize, size: usize) -> Result {
        check(address, size)?;
        let region = self.mappings().region();
        match region.contains(&address) && size <= region.end - address {
            true => Ok(()),
            false => Err(svc::INVALID_MEMORY_REGION),
        }
    }

    fn map(&mut self, address: usize, size: usize, memory: &File, page: Page) -> Result {
        // The host can have larger pages. Addresses that do not fit them count as used.
        if !address.is_multiple_of(host::page_size())
            || pages(address, size).any(|page| self.pages.contains_key(&page))
        {
            return Err(svc::INVALID_CURRENT_MEMORY);
        }
        let is_writable = page.permission.contains(MemoryPermission::WRITE);
        self.mappings().map(address, size, memory, is_writable);
        self.pages
            .extend(pages(address, size).map(|address| (address, page)));
        Ok(())
    }

    fn unmap(&mut self, address: usize, size: usize, state: MemoryState) -> Result {
        let is_mapped = |page| {
            self.pages
                .get(&page)
                .is_some_and(|page| page.state == state)
        };
        if !pages(address, size).all(is_mapped) {
            return Err(svc::INVALID_CURRENT_MEMORY);
        }
        for page in pages(address, size) {
            self.pages.remove(&page);
        }
        self.mappings().unmap(address, size);
        Ok(())
    }

    /// Maps new memory.
    pub fn map_pages(&mut self, address: usize, size: usize, state: MemoryState) -> Result {
        self.check_mapping(address, size)?;
        let page = Page { state, ..NORMAL };
        self.map(address, size, &host::create_memory(size), page)
    }

    pub fn unmap_pages(&mut self, address: usize, size: usize, state: MemoryState) -> Result {
        self.check_mapping(address, size)?;
        self.unmap(address, size, state)
    }

    pub fn query(&mut self, address: usize) -> MemoryInfo {
        let start = address & !(PAGE_SIZE - 1);
        let page_at = |page: usize| self.pages.get(&page).copied().unwrap_or(FREE);
        let page = page_at(start);
        let end_of_time = usize::MAX & !(PAGE_SIZE - 1);
        let (first, last) = if page == FREE {
            let before = self.pages.range(..start).next_back();
            let after = self.pages.range(start..).next();
            (
                before.map_or(0, |(page, _)| page + PAGE_SIZE),
                after.map_or(end_of_time, |(page, _)| *page),
            )
        } else {
            let mut first = start;
            while page_at(first - PAGE_SIZE) == page {
                first -= PAGE_SIZE;
            }
            let mut last = start + PAGE_SIZE;
            while page_at(last) == page {
                last += PAGE_SIZE;
            }
            (first, last)
        };
        MemoryInfo {
            base_address: first as u64,
            size: (last - first) as u64,
            state: page.state,
            attribute: page.attribute,
            permission: page.permission,
            ..MemoryInfo::default()
        }
    }

    pub fn info(&mut self, kind: InfoType) -> Option<u64> {
        Some(match kind {
            InfoType::HEAP_REGION_ADDRESS => self.heap.address() as u64,
            InfoType::ALIAS_REGION_ADDRESS => self.alias.address() as u64,
            InfoType::HEAP_REGION_SIZE | InfoType::ALIAS_REGION_SIZE => Region::SIZE as u64,
            InfoType::ASLR_REGION_ADDRESS => self.mappings().region().start as u64,
            InfoType::ASLR_REGION_SIZE => MAPPINGS_SIZE as u64,
            InfoType::ALIAS_REGION_EXTRA_SIZE
            | InfoType::SYSTEM_RESOURCE_SIZE_USED
            | InfoType::SHADOW_STACK_REGION_ADDRESS
            | InfoType::SHADOW_STACK_REGION_SIZE => 0,
            InfoType::SYSTEM_RESOURCE_SIZE_TOTAL => Region::SIZE as u64,
            InfoType::STACK_REGION_ADDRESS => 0x10_0000_0000,
            InfoType::STACK_REGION_SIZE => 0x8000_0000,
            InfoType::TOTAL_MEMORY_SIZE => Region::SIZE as u64,
            InfoType::USED_MEMORY_SIZE => (self.pages.len() * PAGE_SIZE) as u64,
            _ => return None,
        })
    }
}

pub struct SharedMemory {
    memory: File,
    size: usize,
    owner: MemoryPermission,
    remote: MemoryPermission,
}

pub struct TransferMemory {
    memory: File,
    address: usize,
    size: usize,
    permission: MemoryPermission,
    /// Whether the owner cannot use the memory in other ways.
    is_locked: bool,
    is_mapped: bool,
}

/// Copies pages between two addresses.
///
/// # Safety
///
/// Both ranges must be valid, the second one for writes.
unsafe fn copy(from: usize, to: usize, size: usize) {
    let from = core::ptr::with_exposed_provenance::<u8>(from);
    let to = core::ptr::with_exposed_provenance_mut(to);
    // SAFETY: The caller upholds the contract.
    unsafe { core::ptr::copy(from, to, size) };
}

impl TransferMemory {
    fn range(&self) -> Range<usize> {
        self.address..self.address + self.size
    }

    fn state(&self) -> MemoryState {
        match self.permission {
            MemoryPermission::NONE => MemoryState::TRANSFERED,
            _ => MemoryState::SHARED_TRANSFERED,
        }
    }
}

impl Kernel {
    pub fn create_shared_memory(
        &mut self,
        size: usize,
        owner: MemoryPermission,
        remote: MemoryPermission,
    ) -> Result<u32> {
        check(0, size)?;
        if !matches!(owner, MemoryPermission::READ | MemoryPermission::READ_WRITE)
            || !matches!(
                remote,
                MemoryPermission::READ | MemoryPermission::READ_WRITE | MemoryPermission::DONT_CARE
            )
        {
            return Err(svc::INVALID_NEW_MEMORY_PERMISSION);
        }
        self.shared_memory.push(SharedMemory {
            memory: host::create_memory(size),
            size,
            owner,
            remote,
        });
        Ok(self.add_handle(Object::SharedMemory(self.shared_memory.len() - 1)))
    }

    pub fn map_shared_memory(
        &mut self,
        handle: Handle,
        address: usize,
        size: usize,
        permission: MemoryPermission,
    ) -> Result {
        check(address, size)?;
        if !matches!(
            permission,
            MemoryPermission::READ | MemoryPermission::READ_WRITE
        ) {
            return Err(svc::INVALID_NEW_MEMORY_PERMISSION);
        }
        let Object::SharedMemory(index) = self.object(handle)? else {
            return Err(svc::INVALID_HANDLE);
        };
        self.memory.check_mapping(address, size)?;
        let shared = &self.shared_memory[index];
        if size != shared.size {
            return Err(svc::INVALID_SIZE);
        }
        // There is only one process, which can be on either side.
        if permission != shared.owner
            && permission != shared.remote
            && shared.remote != MemoryPermission::DONT_CARE
        {
            return Err(svc::INVALID_NEW_MEMORY_PERMISSION);
        }
        let page = Page {
            state: MemoryState::SHARED,
            permission,
            attribute: MemoryAttribute::empty(),
        };
        self.memory.map(address, size, &shared.memory, page)
    }

    pub fn unmap_shared_memory(&mut self, handle: Handle, address: usize, size: usize) -> Result {
        check(address, size)?;
        let Object::SharedMemory(index) = self.object(handle)? else {
            return Err(svc::INVALID_HANDLE);
        };
        self.memory.check_mapping(address, size)?;
        if size != self.shared_memory[index].size {
            return Err(svc::INVALID_SIZE);
        }
        self.memory.unmap(address, size, MemoryState::SHARED)
    }

    pub fn create_transfer_memory(
        &mut self,
        address: usize,
        size: usize,
        permission: MemoryPermission,
    ) -> Result<u32> {
        check(address, size)?;
        if !matches!(
            permission,
            MemoryPermission::NONE | MemoryPermission::READ | MemoryPermission::READ_WRITE
        ) {
            return Err(svc::INVALID_NEW_MEMORY_PERMISSION);
        }
        let is_used = |other: &TransferMemory| {
            let other = (other.is_locked).then(|| other.range());
            other.is_some_and(|other| address < other.end && other.start < address + size)
        };
        if self.transfer_memory.iter().any(is_used) {
            return Err(svc::INVALID_CURRENT_MEMORY);
        }
        self.memory.set_permission(address, size, permission)?;
        self.transfer_memory.push(TransferMemory {
            memory: host::create_memory(size),
            address,
            size,
            permission,
            is_locked: true,
            is_mapped: false,
        });
        Ok(self.add_handle(Object::TransferMemory(self.transfer_memory.len() - 1)))
    }

    /// Checks a mapping of transfer memory and returns its index.
    fn transfer_memory(&mut self, handle: Handle, address: usize, size: usize) -> Result<usize> {
        let Object::TransferMemory(index) = self.object(handle)? else {
            return Err(svc::INVALID_HANDLE);
        };
        self.memory.check_mapping(address, size)?;
        match self.transfer_memory[index].size == size {
            true => Ok(index),
            false => Err(svc::INVALID_SIZE),
        }
    }

    pub fn map_transfer_memory(
        &mut self,
        handle: Handle,
        address: usize,
        size: usize,
        permission: MemoryPermission,
    ) -> Result {
        check(address, size)?;
        let index = self.transfer_memory(handle, address, size)?;
        let transfer = &mut self.transfer_memory[index];
        if permission != transfer.permission || transfer.is_mapped {
            return Err(svc::INVALID_STATE);
        }
        let page = Page {
            state: transfer.state(),
            permission: MemoryPermission::READ_WRITE,
            attribute: MemoryAttribute::empty(),
        };
        self.memory.map(address, size, &transfer.memory, page)?;
        transfer.is_mapped = true;
        // SAFETY: The owner lent the memory to the kernel, and the mapping is new.
        unsafe { copy(transfer.address, address, size) };
        Ok(())
    }

    pub fn unmap_transfer_memory(&mut self, handle: Handle, address: usize, size: usize) -> Result {
        check(address, size)?;
        let index = self.transfer_memory(handle, address, size)?;
        let transfer = &mut self.transfer_memory[index];
        let pages = pages(address, size);
        let is_mapped = |page| {
            self.memory
                .pages
                .get(&page)
                .is_some_and(|page| page.state == transfer.state())
        };
        if !pages.clone().all(is_mapped) {
            return Err(svc::INVALID_CURRENT_MEMORY);
        }
        // SAFETY: The owner lent the memory to the kernel, and the mapping still exists.
        unsafe { copy(address, transfer.address, size) };
        transfer.is_mapped = false;
        self.memory.unmap(address, size, transfer.state())
    }

    pub fn on_transfer_memory_closed(&mut self, index: usize) {
        let transfer = &mut self.transfer_memory[index];
        // The owner never gets it back while it is mapped.
        if !transfer.is_mapped {
            transfer.is_locked = false;
            let (address, size) = (transfer.address, transfer.size);
            let _ = self
                .memory
                .set_permission(address, size, MemoryPermission::READ_WRITE);
        }
    }
}
