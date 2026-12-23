// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The address space of the simulated process.

use core::alloc::Layout;
use core::ptr::NonNull;
use std::collections::BTreeMap;

use ams_results::{Result, svc};
use ams_svc::{
    HEAP_SIZE_ALIGNMENT, InfoType, MemoryAttribute, MemoryInfo, MemoryPermission, MemoryState,
};

const PAGE_SIZE: usize = 0x1000;

/// Address space that the host reserves on first use and only backs with memory where it is used.
struct Region {
    memory: Option<NonNull<u8>>,
}

impl Region {
    const SIZE: usize = 0x1000_0000;
    const LAYOUT: Layout = match Layout::from_size_align(Self::SIZE, HEAP_SIZE_ALIGNMENT) {
        Ok(layout) => layout,
        Err(_) => unreachable!(),
    };

    fn start(&mut self) -> NonNull<u8> {
        *self.memory.get_or_insert_with(|| {
            // SAFETY: The layout is not empty.
            let memory = unsafe { std::alloc::alloc_zeroed(Self::LAYOUT) };
            NonNull::new(memory).expect("the host has no memory")
        })
    }

    fn address(&mut self) -> usize {
        self.start().as_ptr().expose_provenance()
    }

    fn contains(&mut self, address: usize) -> bool {
        self.memory.is_some() && (self.address()..self.address() + Self::SIZE).contains(&address)
    }
}

impl Drop for Region {
    fn drop(&mut self) {
        if let Some(memory) = self.memory {
            // SAFETY: It is from the same allocator, and the simulation is over.
            unsafe { std::alloc::dealloc(memory.as_ptr(), Self::LAYOUT) };
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Page {
    state: MemoryState,
    permission: MemoryPermission,
    attribute: MemoryAttribute,
}

pub struct Memory {
    heap: Region,
    heap_size: usize,
    alias: Region,
    pages: BTreeMap<usize, Page>,
}

// SAFETY: The regions are only addresses here.
unsafe impl Send for Memory {}

impl Default for Memory {
    fn default() -> Self {
        Self {
            heap: Region { memory: None },
            heap_size: 0,
            alias: Region { memory: None },
            pages: BTreeMap::new(),
        }
    }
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

fn check(address: usize, size: usize) -> Result {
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
        Ok(self.heap.start().as_ptr())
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
            InfoType::ASLR_REGION_ADDRESS => 0x800_0000,
            InfoType::ASLR_REGION_SIZE => 0x7F_F800_0000,
            InfoType::STACK_REGION_ADDRESS => 0x10_0000_0000,
            InfoType::STACK_REGION_SIZE => 0x8000_0000,
            InfoType::TOTAL_MEMORY_SIZE => Region::SIZE as u64,
            InfoType::USED_MEMORY_SIZE => (self.pages.len() * PAGE_SIZE) as u64,
            _ => return None,
        })
    }
}
