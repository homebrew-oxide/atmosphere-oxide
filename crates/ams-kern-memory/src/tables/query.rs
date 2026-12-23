// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Questions about an address space.

use ams_kern_core::address::{PAGE_SIZE, PhysicalAddress, ProcessAddress};
use ams_kern_core::memory::{Attribute, DisableMerge, Info, Permission, State};
use ams_results::{Error, svc};
use ams_svc::MemoryState;
use ams_svc::lp64::PhysicalMemoryInfo;

use super::update::Entries;
use super::{Expected, Region, Table};

impl Table {
    /// Returns the region for memory with a state.
    #[doc(alias = "GetRegionAddress", alias = "GetRegionSize")]
    pub fn region(&self, state: MemoryState) -> Region {
        self.regions.of(state)
    }

    /// Returns all addresses that the table can translate.
    #[doc(alias = "GetAddressSpaceStart", alias = "GetAddressSpaceSize")]
    pub fn address_space(&self) -> Region {
        self.regions.all
    }

    #[doc(alias = "GetAliasRegionExtraSize")]
    pub fn alias_extra_size(&self) -> usize {
        self.regions.alias_extra_size
    }

    /// Returns whether a range is in the address space.
    #[doc(alias = "Contains")]
    pub fn contains(&self, address: ProcessAddress, size: usize) -> bool {
        self.regions.all.contains(address, size)
    }

    /// Returns whether memory with a state can be at a place.
    pub fn can_contain(&self, address: ProcessAddress, size: usize, state: MemoryState) -> bool {
        self.regions.can_contain(address, size, state)
    }

    #[doc(alias = "IsInAliasRegion")]
    pub fn is_in_alias_region(&self, address: ProcessAddress, size: usize) -> bool {
        self.contains(address, size) && self.regions.alias.contains(address, size)
    }

    /// Returns whether a range can have memory that is mapped as unsafe. That is
    /// not in the region for aliases, but in the one for code.
    #[doc(alias = "IsInUnsafeAliasRegion")]
    pub fn is_in_unsafe_alias_region(&self, address: ProcessAddress, size: usize) -> bool {
        self.can_contain(address, size, MemoryState::ALIAS_CODE)
    }

    /// Returns whether a range has a part of the region for shadow stacks.
    #[doc(alias = "IsInShadowStackRegion")]
    pub fn is_in_shadow_stack_region(&self, address: ProcessAddress, size: usize) -> bool {
        let region = self.regions.of(MemoryState::SHADOW_STACK);
        region.overlaps(address, size)
    }

    /// Returns whether a process can give this range to the kernel.
    #[doc(alias = "IsSafeUserPointer")]
    pub fn is_safe_user_pointer(&self, address: ProcessAddress, size: usize) -> bool {
        self.contains(address, size) && !self.is_in_shadow_stack_region(address, size)
    }

    /// Returns the memory block at an address. There is a block without access after
    /// the end of the address space.
    #[doc(alias = "QueryInfo")]
    pub fn query(&self, address: ProcessAddress) -> Result<Info, Error> {
        if !self.contains(address, 1) {
            let end = self.regions.all.end;
            return Ok(Info {
                address: end,
                size: ProcessAddress::NULL - end,
                state: State::INACCESSIBLE,
                permission: Permission::empty(),
                attribute: Attribute::empty(),
                original_permission: Permission::empty(),
                ipc_lock_count: 0,
                device_use_count: 0,
                disable_merge: DisableMerge::empty(),
                ipc_disable_merge_count: 0,
                device_disable_merge_left_count: 0,
                device_disable_merge_right_count: 0,
            });
        }
        let block = self.lock().state.blocks.find(address);
        let block = block.ok_or(svc::INVALID_CURRENT_MEMORY)?;
        Ok(block.info())
    }

    /// Returns the physical memory behind an address, as far as it has no gap
    /// inside of the memory block.
    pub fn query_physical_address(
        &self,
        address: ProcessAddress,
    ) -> Result<PhysicalMemoryInfo, Error> {
        let table = self.lock();
        let address = address.align_down(PAGE_SIZE);
        let block = table.state.blocks.find(address);
        let block = block.ok_or(svc::INVALID_CURRENT_MEMORY)?;
        Expected::flags(State::CAN_QUERY_PHYSICAL)
            .permission(Permission::USER_READ_EXECUTE, Permission::USER_READ)
            .check(&block)?;
        let mut start = block.address;
        for run in table.runs(block.address, block.size) {
            if address < start + run.size {
                let physical = run.start.ok_or(svc::INVALID_CURRENT_MEMORY)?;
                return Ok(PhysicalMemoryInfo {
                    physical_address: physical.get(),
                    virtual_address: start.get(),
                    size: run.size as u64,
                });
            }
            start += run.size;
        }
        unreachable!("the block contains the address")
    }

    #[doc(alias = "GetPhysicalAddress")]
    pub fn physical_address(&self, address: ProcessAddress) -> Option<PhysicalAddress> {
        self.lock().physical_address(address)
    }

    /// Returns the size of the heap and of the physical memory that is mapped
    /// without it.
    #[doc(alias = "GetNormalMemorySize")]
    pub fn normal_memory_size(&self) -> usize {
        let state = &self.lock().state;
        state.heap_end - self.regions.heap.start + state.mapped_physical
    }

    /// Returns the size of all memory with a state.
    #[doc(
        alias = "GetCodeSize",
        alias = "GetCodeDataSize",
        alias = "GetAliasCodeSize",
        alias = "GetAliasCodeDataSize"
    )]
    pub fn size_of_state(&self, state: State) -> usize {
        let table = self.lock();
        let blocks = table.state.blocks.blocks_from(self.regions.all.start);
        blocks
            .filter(|block| block.state == state)
            .map(|block| block.size)
            .sum()
    }

    /// Calls `print` with each memory block.
    #[doc(alias = "DumpMemoryBlocks")]
    pub fn for_each_block(&self, mut print: impl FnMut(&Info)) {
        let table = self.lock();
        let blocks = table.state.blocks.blocks_from(self.regions.all.start);
        blocks.for_each(|block| print(&block));
    }

    /// Calls `print` with the start of each mapped part of a range, its physical
    /// address and its size.
    #[doc(alias = "DumpPageTable")]
    pub fn for_each_mapping(
        &self,
        region: &Region,
        mut print: impl FnMut(ProcessAddress, PhysicalAddress, usize),
    ) {
        let table = self.lock();
        let mut address = region.start;
        for run in table.runs(region.start, region.size()) {
            if let Some(start) = run.start {
                print(address, start, run.size);
            }
            address += run.size;
        }
    }

    /// Returns the number of pages that the table itself uses.
    #[doc(alias = "CountPageTables")]
    pub fn count_tables(&self) -> usize {
        let _locked = self.lock();
        let entries = Entries::new(self.memory.linear(), self.process_space);
        self.entries.count_tables(&entries)
    }
}
