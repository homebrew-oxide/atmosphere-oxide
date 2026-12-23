// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Registers of devices and other physical memory outside of the pools.
//!
//! The layout says what a process can get of it.

use ams_kern_base::cache;
use ams_kern_core::address::{PAGE_SIZE, PhysicalAddress, ProcessAddress};
use ams_kern_core::memory::{Attribute, DisableMerge, Permission, State};
use ams_kern_core::page_table::MemoryType;
use ams_results::{Error, svc};
use ams_svc::{MemoryMapping, MemoryPermission, MemoryState};

use super::mapping::{NO_MERGE_CHANGE, block};
use super::update::{BLOCK_SIZES, Merging, Properties, Refresh, Updater};
use super::{Expected, LockedTable, Region, Table};
use crate::blocks;
use crate::layout::region::RegionType;

/// Returns whether a process can map something with this type.
fn is_allowed(region_type: RegionType, permission: Permission) -> bool {
    let is_writable = permission == Permission::USER_READ_WRITE;
    !region_type.is_derived_from(RegionType::NO_USER_MAP)
        && !(is_writable && region_type.is_derived_from(RegionType::USER_READ_ONLY))
}

const fn registers(permission: Permission, merging: Merging) -> Properties {
    Properties {
        permission,
        memory_type: MemoryType::DeviceStrict,
        merging,
    }
}

impl LockedTable<'_> {
    /// Finds a place where physical memory can be mapped with large blocks.
    fn find_place_for(
        &self,
        region: &Region,
        physical: PhysicalAddress,
        size: usize,
    ) -> Result<ProcessAddress, Error> {
        let num_pages = size / PAGE_SIZE;
        let end = physical + size;
        BLOCK_SIZES
            .into_iter()
            .rev()
            .filter(|size| physical.align_up(*size) + *size <= end.align_down(*size))
            .find_map(|size| self.find_place(region, num_pages, size).ok())
            .ok_or(svc::OUT_OF_MEMORY)
    }

    /// Maps devices, but does not change the memory blocks.
    #[doc(alias = "MapIoImpl")]
    pub(super) fn map_device(
        &self,
        updater: &mut Updater<'_>,
        physical: PhysicalAddress,
        size: usize,
        state: State,
        permission: Permission,
    ) -> Result<ProcessAddress, Error> {
        let table = self.table;
        let layout = table.memory.layout();
        let parts = layout.physical_regions.parts(physical.get(), size);
        let is_device = |region_type: RegionType| {
            !region_type.is_derived_from(RegionType::DRAM) && is_allowed(region_type, permission)
        };
        if !parts.is_some_and(|parts| parts.iter().all(|region| is_device(region.region_type))) {
            return Err(svc::INVALID_ADDRESS);
        }
        let region = table.regions.of(MemoryState::STATIC);
        let address = self.find_place_for(&region, physical, size)?;
        let merging = Merging::DISABLE_HEAD;
        let properties = if state == State::IO_REGISTER {
            registers(permission, merging)
        } else {
            Properties::new(permission, merging)
        };
        updater.map(address, physical, size / PAGE_SIZE, &properties, false)?;
        Ok(address)
    }
}

impl Table {
    /// Maps registers of devices at a free place. They stay until the end of the
    /// process.
    #[doc(alias = "MapIo")]
    pub fn map_io(
        &self,
        physical: PhysicalAddress,
        size: usize,
        permission: Permission,
    ) -> Result<(), Error> {
        let mut table = self.lock();
        let mut spare = table.spare_blocks(blocks::MAX_SPARE_BLOCKS)?;
        let state = State::IO_REGISTER;
        let address = table.map_device(&mut table.updater(), physical, size, state, permission)?;
        table.state.blocks.update(
            &mut spare,
            address,
            size / PAGE_SIZE,
            &blocks::Properties {
                attribute: Attribute::LOCKED,
                ..block(state, permission)
            },
            DisableMerge::NORMAL,
            NO_MERGE_CHANGE,
        );
        Ok(())
    }

    /// Maps a part of a device at an address. The caller has checked that the
    /// process can have it.
    #[doc(alias = "MapIoRegion")]
    pub fn map_io_region(
        &self,
        address: ProcessAddress,
        physical: PhysicalAddress,
        size: usize,
        mapping: MemoryMapping,
        permission: MemoryPermission,
    ) -> Result<(), Error> {
        let num_pages = size / PAGE_SIZE;
        let mut table = self.lock();
        let common = table.check(address, size, &Expected::FREE)?;
        let mut spare = table.spare_blocks(common.num_blocks)?;
        let permission = Permission::from(permission);
        let merging = Merging::DISABLE_HEAD;
        let properties = if mapping == MemoryMapping::IO_REGISTER {
            registers(permission, merging)
        } else {
            Properties::new(permission, merging).uncached(mapping == MemoryMapping::UNCACHED)
        };
        table
            .updater()
            .map(address, physical, num_pages, &properties, false)?;
        table.state.blocks.update(
            &mut spare,
            address,
            num_pages,
            &blocks::Properties {
                attribute: Attribute::LOCKED,
                ..block(state_of(mapping), permission)
            },
            DisableMerge::NORMAL,
            NO_MERGE_CHANGE,
        );
        Ok(())
    }

    /// Reverses [`Table::map_io_region`] in the current process.
    #[doc(alias = "UnmapIoRegion")]
    pub fn unmap_io_region(
        &self,
        address: ProcessAddress,
        physical: PhysicalAddress,
        size: usize,
        mapping: MemoryMapping,
    ) -> Result<(), Error> {
        let num_pages = size / PAGE_SIZE;
        let mut table = self.lock();
        let expected =
            Expected::exactly(state_of(mapping)).attribute(Attribute::all(), Attribute::LOCKED);
        let common = table.check(address, size, &expected)?;
        let run = table.runs(address, size).next();
        if run.is_none_or(|run| run.start != Some(physical) || run.size != size) {
            return Err(svc::INVALID_MEMORY_REGION);
        }
        let mut spare = table.spare_blocks(common.num_blocks)?;
        if mapping == MemoryMapping::MEMORY {
            let properties = Properties::new(common.permission, Merging::empty()).uncached(true);
            table
                .updater()
                .change(address, num_pages, &properties, Refresh::Yes, false)
                .expect("the pages are in the table");
            // This can take long. The attribute keeps others from changing the range.
            drop(table);
            cache::flush_process(address, size).expect("the range is mapped");
            table = self.lock();
        }
        table
            .updater()
            .unmap(address, num_pages, false)
            .expect("the pages are in the table");
        table.mark_free(&mut spare, address, num_pages);
        Ok(())
    }

    /// Maps a part of the main memory that is not from a pool at a free place.
    #[doc(alias = "MapStatic")]
    pub fn map_static(
        &self,
        physical: PhysicalAddress,
        size: usize,
        permission: Permission,
    ) -> Result<(), Error> {
        let num_pages = size / PAGE_SIZE;
        let layout = self.memory.layout();
        let Some([part]) = layout.physical_regions.parts(physical.get(), size) else {
            return Err(svc::INVALID_ADDRESS);
        };
        if !part.region_type.is_derived_from(RegionType::DRAM)
            || !is_allowed(part.region_type, permission)
        {
            return Err(svc::INVALID_ADDRESS);
        }
        let mut table = self.lock();
        let region = self.regions.of(MemoryState::STATIC);
        let address = table.find_place_for(&region, physical, size)?;
        let mut spare = table.spare_blocks(blocks::MAX_SPARE_BLOCKS)?;
        let properties = Properties::new(permission, Merging::DISABLE_HEAD);
        table
            .updater()
            .map(address, physical, num_pages, &properties, false)?;
        table.state.blocks.update(
            &mut spare,
            address,
            num_pages,
            &block(State::STATIC, permission),
            DisableMerge::NORMAL,
            NO_MERGE_CHANGE,
        );
        Ok(())
    }

    /// Maps the first region with a type.
    #[doc(alias = "MapRegion")]
    pub fn map_region(&self, region_type: RegionType, permission: Permission) -> Result<(), Error> {
        let layout = self.memory.layout();
        let region = layout.physical_regions.derived_from(region_type).next();
        let region = region.ok_or(svc::OUT_OF_RANGE)?;
        let start = PhysicalAddress::new(region.start);
        self.map_static(start, region.size(), permission)
            .map_err(|error| match error {
                svc::INVALID_ADDRESS => svc::OUT_OF_RANGE,
                error => error,
            })
    }

    /// Returns where a range of a device is mapped.
    #[doc(alias = "QueryIoMapping")]
    pub fn query_io_mapping(
        &self,
        physical: PhysicalAddress,
        size: usize,
    ) -> Result<ProcessAddress, Error> {
        self.query_mapping(physical, size, MemoryState::IO)
    }

    /// Returns where a range from [`Table::map_static`] is mapped.
    #[doc(alias = "QueryStaticMapping")]
    pub fn query_static_mapping(
        &self,
        physical: PhysicalAddress,
        size: usize,
    ) -> Result<ProcessAddress, Error> {
        self.query_mapping(physical, size, MemoryState::STATIC)
    }

    #[doc(alias = "QueryMappingImpl")]
    fn query_mapping(
        &self,
        physical: PhysicalAddress,
        size: usize,
        state: MemoryState,
    ) -> Result<ProcessAddress, Error> {
        let end = physical.checked_add(size).filter(|end| physical < *end);
        let end = end.ok_or(svc::NOT_FOUND)?;
        let region = self.regions.of(state);
        let expected = Expected::ANY
            .state(State::MASK, State::from_bits_retain(state.0))
            .permission(Permission::USER_READ, Permission::USER_READ);
        let table = self.lock();
        let mut next = region.start;
        for run in table.runs(region.start, region.size()) {
            let address = next;
            next += run.size;
            // Upstream compares the last part with a state without flags, which nothing
            // has.
            if next == region.end {
                break;
            }
            if let Some(start) = run.start
                && start <= physical
                && end <= start + run.size
            {
                let address = address + (physical - start);
                if table.check(address, size, &expected).is_ok() {
                    return Ok(address);
                }
            }
        }
        Err(svc::NOT_FOUND)
    }
}

const fn state_of(mapping: MemoryMapping) -> State {
    if mapping.0 == MemoryMapping::MEMORY.0 {
        State::IO_MEMORY
    } else {
        State::IO_REGISTER
    }
}
