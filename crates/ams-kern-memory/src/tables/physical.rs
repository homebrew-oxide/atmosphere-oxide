// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Memory that a process maps at an address of its choice.

use ams_kern_base::resource_limit::Reservation;
use ams_kern_core::address::{PAGE_SIZE, ProcessAddress};
use ams_kern_core::memory::{DisableMerge, Permission, State};
use ams_kern_core::resource::Resource;
use ams_results::{Error, svc};

use super::mapping::{NO_MERGE_CHANGE, block, commit};
use super::update::{Merging, Properties, Updater};
use super::{Expected, LockedPair, LockedTable, Region, Table};
use crate::blocks;
use crate::pages::group::{NewPages, PageGroup};
use crate::pages::manager::Pool;

/// Where memory comes from that devices can reach on their own.
#[doc(alias = "GetInsecureMemoryPool")]
const INSECURE_POOL: Pool = Pool::SystemNonSecure;

const NEW: blocks::Properties = block(State::NORMAL, Permission::USER_READ_WRITE);

impl LockedTable<'_> {
    /// Returns the parts of a range that are in a state, and the block of each.
    fn parts(
        &self,
        range: Region,
        state: State,
    ) -> impl Iterator<Item = (Region, blocks::MemoryBlock)> + use<'_> {
        self.blocks_in(range.start, range.size())
            .filter(move |block| block.state == state)
            .map(move |block| {
                let part = Region {
                    start: block.address.max(range.start),
                    end: block.end_address().min(range.end),
                };
                (part, block)
            })
    }

    fn free_size(&self, range: Region) -> usize {
        let parts = self.parts(range, State::FREE);
        parts.map(|(part, _)| part.size()).sum()
    }

    /// Maps new pages at all free places of a range. If that fails, nothing of it
    /// stays.
    fn fill_gaps(
        &self,
        updater: &mut Updater<'_>,
        range: Region,
        mut pages: NewPages,
    ) -> Result<(), Error> {
        let permission = Permission::USER_READ_WRITE;
        let mut map = |part: Region| {
            let num_pages = part.size() / PAGE_SIZE;
            let mut group = NewPages::adopt(self.table.new_group());
            pages.move_to(&mut group, num_pages)?;
            let merging = if part.start == self.table.regions.alias.start {
                Merging::DISABLE_HEAD
            } else {
                Merging::empty()
            };
            let properties = Properties::new(permission, merging);
            let group = group.into_group();
            updater.map_group(part.start, &group, num_pages, &properties, true, false)
        };
        let mut parts = self.parts(range, State::FREE);
        let failed = parts.find_map(|(part, _)| map(part).err().map(|error| (part, error)));
        let Some((failed, error)) = failed else {
            return Ok(());
        };
        for (part, _) in self.parts(range, State::FREE) {
            if part.start == failed.start {
                break;
            }
            updater
                .unmap(part.start, part.size() / PAGE_SIZE, true)
                .expect("the tables of the mapping can be used again");
        }
        Err(error)
    }
}

impl Table {
    /// Maps new memory where a range has none yet.
    ///
    /// `process_id` is the one of the current process, which can have a pool that is
    /// [optimized](crate::pages::manager::MemoryManager::set_optimized_process) for
    /// it.
    #[doc(alias = "MapPhysicalMemory")]
    pub fn map_memory(
        &self,
        address: ProcessAddress,
        size: usize,
        process_id: u64,
    ) -> Result<(), Error> {
        let _physical = self.physical.lock();
        let range = Region::new(address, size);
        loop {
            let new_size = self.lock().free_size(range);
            if new_size == 0 {
                return Ok(());
            }
            let reservation = self.reserve_memory(new_size)?;
            let mut group = self.new_group();
            self.memory.manager().allocate_for_process(
                &mut group,
                new_size / PAGE_SIZE,
                self.placement,
                process_id,
                self.fill.heap,
            )?;
            let pages = NewPages::adopt(group);

            let mut table = self.lock();
            if table.free_size(range) != new_size {
                // Another thread has changed the range since then.
                continue;
            }
            let num_blocks = table.parts(range, State::FREE).map(|(part, block)| {
                usize::from(block.address < part.start)
                    + usize::from(part.end < block.end_address())
            });
            let num_blocks = num_blocks.sum();
            let mut spare = table.spare_blocks(num_blocks)?;
            let mut updater = table.updater();
            table.fill_gaps(&mut updater, range, pages)?;
            commit(reservation);
            table.state.mapped_physical += new_size;
            let set = if address == self.regions.alias.start {
                DisableMerge::NORMAL
            } else {
                NO_MERGE_CHANGE
            };
            table.state.blocks.update_matching(
                &mut spare,
                address,
                size / PAGE_SIZE,
                &blocks::Properties::FREE,
                &NEW,
                set,
            );
            return Ok(());
        }
    }

    /// Unmaps the memory of a range, which can also have gaps.
    #[doc(alias = "UnmapPhysicalMemory")]
    pub fn unmap_memory(&self, address: ProcessAddress, size: usize) -> Result<(), Error> {
        let _physical = self.physical.lock();
        let mut table = self.lock();
        let range = Region::new(address, size);
        let is_possible = |block: blocks::MemoryBlock| {
            block.state == State::FREE || block.state == State::NORMAL && block.attribute.is_empty()
        };
        if !table.blocks_in(address, size).all(is_possible) {
            return Err(svc::INVALID_CURRENT_MEMORY);
        }
        let mut mapped: Option<Region> = None;
        let mut mapped_size = 0;
        let mut num_blocks = 0;
        for (part, block) in table.parts(range, State::NORMAL) {
            num_blocks += usize::from(block.address < part.start);
            num_blocks += usize::from(part.end < block.end_address());
            mapped_size += part.size();
            mapped.get_or_insert(part).end = part.end;
        }
        let Some(mapped) = mapped else {
            return Ok(());
        };
        let mut spare = table.spare_blocks(num_blocks)?;
        let mut updater = table.updater();
        updater.separate(mapped.start, mapped.size() / PAGE_SIZE, false)?;
        for (part, _) in table.parts(range, State::NORMAL) {
            updater
                .unmap(part.start, part.size() / PAGE_SIZE, false)
                .expect("the pages are separate already");
        }
        table.state.mapped_physical -= mapped_size;
        self.limit()
            .release(Resource::PhysicalMemory, mapped_size as i64);
        let first = table.state.blocks.find(address);
        let clears_start = address == self.regions.alias.start
            && first.is_some_and(|block| block.state == State::NORMAL && block.address == address);
        let clear = if clears_start {
            DisableMerge::NORMAL
        } else {
            NO_MERGE_CHANGE
        };
        table.state.blocks.update(
            &mut spare,
            address,
            size / PAGE_SIZE,
            &blocks::Properties::FREE,
            NO_MERGE_CHANGE,
            clear,
        );
        Ok(())
    }

    /// Maps new pages at a free place, and returns the table that is still locked.
    fn map_new_memory(
        &self,
        address: ProcessAddress,
        size: usize,
        group: &PageGroup,
        state: State,
    ) -> Result<LockedTable<'_>, Error> {
        let num_pages = size / PAGE_SIZE;
        let mut table = self.lock();
        let common = table.check(address, size, &Expected::FREE)?;
        let mut spare = table.spare_blocks(common.num_blocks)?;
        let permission = Permission::USER_READ_WRITE;
        let properties = Properties::new(permission, Merging::DISABLE_HEAD);
        table
            .updater()
            .map_group(address, group, num_pages, &properties, false, false)?;
        table.state.blocks.update(
            &mut spare,
            address,
            num_pages,
            &block(state, permission),
            DisableMerge::NORMAL,
            NO_MERGE_CHANGE,
        );
        Ok(table)
    }

    /// Unmaps memory that [`Table::map_new_memory`] has mapped.
    fn unmap_new_memory(
        table: &mut LockedTable<'_>,
        address: ProcessAddress,
        size: usize,
        state: State,
    ) -> Result<(), Error> {
        let num_pages = size / PAGE_SIZE;
        let expected = Expected::exactly(state)
            .permission(Permission::all(), Permission::USER_READ_WRITE)
            .no_attributes();
        let common = table.check(address, size, &expected)?;
        let mut spare = table.spare_blocks(common.num_blocks)?;
        table.updater().unmap(address, num_pages, false)?;
        table.mark_free(&mut spare, address, num_pages);
        Ok(())
    }

    /// Maps new memory that does not count for the limit of the process, but as
    /// [unsafe memory](crate::unsafe_memory).
    #[doc(alias = "MapPhysicalMemoryUnsafe")]
    pub fn map_unsafe_memory(&self, address: ProcessAddress, size: usize) -> Result<(), Error> {
        let reservation = self.memory.unsafe_memory().reserve(size)?;
        let num_pages = size / PAGE_SIZE;
        let pages = self.allocate_pages_from(Pool::UNSAFE.into(), num_pages, self.fill.heap)?;
        let mut table = self.map_new_memory(address, size, pages.group(), State::NORMAL)?;
        table.state.mapped_unsafe += size;
        reservation.commit();
        Ok(())
    }

    #[doc(alias = "UnmapPhysicalMemoryUnsafe")]
    pub fn unmap_unsafe_memory(&self, address: ProcessAddress, size: usize) -> Result<(), Error> {
        let mut table = self.lock();
        if size > table.state.mapped_unsafe {
            return Err(svc::INVALID_CURRENT_MEMORY);
        }
        Self::unmap_new_memory(&mut table, address, size, State::NORMAL)?;
        self.memory.unsafe_memory().release(size);
        table.state.mapped_unsafe -= size;
        Ok(())
    }

    /// Maps new memory from a pool that devices can reach on their own.
    #[doc(alias = "MapInsecurePhysicalMemory")]
    pub fn map_insecure_memory(&self, address: ProcessAddress, size: usize) -> Result<(), Error> {
        let limit = self.memory.insecure_limit();
        let reservation = Reservation::new(limit, Resource::PhysicalMemory, size as i64);
        let reservation = reservation.ok_or(svc::OUT_OF_MEMORY)?;
        let num_pages = size / PAGE_SIZE;
        let pages = self.allocate_pages_from(INSECURE_POOL.into(), num_pages, self.fill.heap)?;
        let mut table = self.map_new_memory(address, size, pages.group(), State::INSECURE)?;
        table.state.mapped_insecure += size;
        reservation.commit();
        Ok(())
    }

    #[doc(alias = "UnmapInsecurePhysicalMemory")]
    pub fn unmap_insecure_memory(&self, address: ProcessAddress, size: usize) -> Result<(), Error> {
        let mut table = self.lock();
        Self::unmap_new_memory(&mut table, address, size, State::INSECURE)?;
        table.state.mapped_insecure -= size;
        let limit = self.memory.insecure_limit();
        limit.release(Resource::PhysicalMemory, size as i64);
        Ok(())
    }

    /// Unmaps memory of another process from this one. Both ranges must have the
    /// same pages.
    #[doc(alias = "UnmapProcessMemory")]
    pub fn unmap_process_memory(
        &self,
        address: ProcessAddress,
        size: usize,
        owner: &Self,
        owner_address: ProcessAddress,
    ) -> Result<(), Error> {
        let tables = LockedPair::new(owner, self);
        let (theirs, ours) = (&tables.first, tables.second());
        let expected = Expected::exactly(State::SHARED_CODE)
            .permission(Permission::USER_READ_WRITE, Permission::USER_READ_WRITE)
            .no_attributes();
        let common = ours.check(address, size, &expected)?;
        let expected = Expected::flags(State::CAN_MAP_PROCESS).no_attributes();
        theirs.check(owner_address, size, &expected)?;
        if !theirs
            .runs(owner_address, size)
            .eq(ours.runs(address, size))
        {
            return Err(svc::INVALID_MEMORY_REGION);
        }
        let num_pages = size / PAGE_SIZE;
        let mut table = tables.into_second();
        let mut spare = table.spare_blocks(common.num_blocks)?;
        table.updater().unmap(address, num_pages, false)?;
        table.mark_free(&mut spare, address, num_pages);
        Ok(())
    }
}
