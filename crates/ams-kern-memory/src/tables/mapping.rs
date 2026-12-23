// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Mapping and unmapping memory, and changing what a process can do with it.

use ams_kern_base::resource_limit::{Reservation, ResourceLimit};
use ams_kern_base::slab::KRef;
use ams_kern_base::{cache, sched};
use ams_kern_core::address::{PAGE_SIZE, PhysicalAddress, ProcessAddress};
use ams_kern_core::memory::{Attribute, DisableMerge, Permission, State};
use ams_kern_core::resource::Resource;
use ams_results::{Error, svc};
use ams_svc::MemoryPermission;

use super::update::{Merging, Properties, Refresh, Updater};
use super::{Expected, LockedTable, Region, Table};
use crate::blocks::{self, FreeArea};
use crate::pages::group::{OpenPages, PageGroup};
use crate::pages::manager::Placement;

pub(super) const NO_MERGE_CHANGE: DisableMerge = DisableMerge::empty();

/// Which pages a new mapping gets.
#[derive(Clone, Copy, Debug)]
enum Source {
    /// These, and the ones after it.
    At(PhysicalAddress),
    /// New ones from the pool of the process.
    New,
}

/// Returns the properties of a mapping without attributes.
pub(super) const fn block(state: State, permission: Permission) -> blocks::Properties {
    blocks::Properties {
        state,
        permission,
        attribute: Attribute::empty(),
    }
}

/// Keeps memory that [`Table::reserve_memory`] has reserved.
pub(super) fn commit(reservation: Option<Reservation>) {
    if let Some(reservation) = reservation {
        reservation.commit();
    }
}

impl LockedTable<'_> {
    /// Marks a range as free after its pages are gone.
    pub(super) fn mark_free(
        &mut self,
        spare: &mut blocks::SpareBlocks<'_>,
        address: ProcessAddress,
        num_pages: usize,
    ) {
        self.state.blocks.update(
            spare,
            address,
            num_pages,
            &blocks::Properties::FREE,
            NO_MERGE_CHANGE,
            DisableMerge::NORMAL,
        );
    }

    /// Allocates pages and maps them.
    #[doc(alias = "AllocateAndMapPagesImpl")]
    fn map_new_pages(
        &self,
        updater: &mut Updater<'_>,
        address: ProcessAddress,
        num_pages: usize,
        properties: &Properties,
    ) -> Result<(), Error> {
        let pages = self.table.allocate_pages(num_pages, self.table.fill.heap)?;
        updater.map_group(address, pages.group(), num_pages, properties, false, false)
    }

    /// Maps the pages of a group. If that fails, nothing of it stays.
    ///
    /// Each block of the group is mapped on its own, so none of them can be from
    /// several ranges.
    #[doc(alias = "MapPageGroupImpl")]
    pub(super) fn map_page_group(
        &self,
        updater: &mut Updater<'_>,
        start: ProcessAddress,
        group: &PageGroup,
        properties: &Properties,
        can_reuse: bool,
    ) -> Result<(), Error> {
        let mut address = start;
        let mut properties = *properties;
        for block in group.blocks() {
            updater
                .map(
                    address,
                    block.start,
                    block.num_pages,
                    &properties,
                    can_reuse,
                )
                .inspect_err(|_| {
                    assert!(!can_reuse, "there are enough tables");
                    let num_pages = (address - start) / PAGE_SIZE;
                    if num_pages != 0 {
                        updater
                            .unmap(start, num_pages, true)
                            .expect("the tables of the mapping can be used again");
                    }
                })?;
            address += block.size();
            properties.merging = Merging::empty();
        }
        Ok(())
    }

    /// Finds a free range for a new mapping.
    fn find_place(
        &self,
        region: &Region,
        num_pages: usize,
        alignment: usize,
    ) -> Result<ProcessAddress, Error> {
        let area = FreeArea {
            num_pages,
            alignment,
            offset: 0,
            guard_pages: self.table.num_guard_pages(),
        };
        self.find_free_area(region, &area).ok_or(svc::OUT_OF_MEMORY)
    }
}

impl Table {
    /// Takes pages from the pool of the table. All bytes have the value `fill`.
    pub(super) fn allocate_pages(
        &self,
        num_pages: usize,
        fill: u8,
    ) -> Result<OpenPages<PageGroup>, Error> {
        self.allocate_pages_from(self.placement, num_pages, fill)
    }

    pub(super) fn allocate_pages_from(
        &self,
        placement: Placement,
        num_pages: usize,
        fill: u8,
    ) -> Result<OpenPages<PageGroup>, Error> {
        let mut group = self.new_group();
        self.memory
            .manager()
            .allocate(&mut group, num_pages, 1, placement)?;
        for block in group.blocks() {
            self.memory.linear().fill(block.start, block.size(), fill);
        }
        Ok(OpenPages::adopt(group))
    }

    /// Checks that a new mapping fits in a region.
    fn expect_fits(&self, region: &Region, num_pages: usize, state: State) -> Result<(), Error> {
        self.expect_can_contain(region.start, region.size(), state)?;
        if num_pages < region.size() / PAGE_SIZE {
            Ok(())
        } else {
            Err(svc::OUT_OF_MEMORY)
        }
    }

    fn map_anywhere(
        &self,
        region: &Region,
        num_pages: usize,
        alignment: usize,
        source: Source,
        state: State,
        permission: Permission,
    ) -> Result<ProcessAddress, Error> {
        self.expect_fits(region, num_pages, state)?;
        let mut table = self.lock();
        let address = table.find_place(region, num_pages, alignment)?;
        let mut spare = table.spare_blocks(blocks::MAX_SPARE_BLOCKS)?;
        let mut updater = table.updater();
        let properties = Properties::new(permission, Merging::DISABLE_HEAD);
        match source {
            Source::At(physical) => {
                updater.map(address, physical, num_pages, &properties, false)?;
            }
            Source::New => table.map_new_pages(&mut updater, address, num_pages, &properties)?,
        }
        table.state.blocks.update(
            &mut spare,
            address,
            num_pages,
            &block(state, permission),
            DisableMerge::NORMAL,
            NO_MERGE_CHANGE,
        );
        Ok(address)
    }

    /// Maps pages at a free place in `region`.
    #[doc(alias = "MapPages")]
    pub fn map_physical_in(
        &self,
        region: &Region,
        physical: PhysicalAddress,
        num_pages: usize,
        alignment: usize,
        state: State,
        permission: Permission,
    ) -> Result<ProcessAddress, Error> {
        let source = Source::At(physical);
        self.map_anywhere(region, num_pages, alignment, source, state, permission)
    }

    /// Maps pages at a free place in the region for `state`.
    #[doc(alias = "MapPages")]
    pub fn map_physical(
        &self,
        physical: PhysicalAddress,
        num_pages: usize,
        alignment: usize,
        state: State,
        permission: Permission,
    ) -> Result<ProcessAddress, Error> {
        let region = self.regions.of(state.user_state());
        self.map_physical_in(&region, physical, num_pages, alignment, state, permission)
    }

    /// Maps new pages at a free place in the region for `state`.
    #[doc(alias = "MapPages")]
    pub fn map_new(
        &self,
        num_pages: usize,
        state: State,
        permission: Permission,
    ) -> Result<ProcessAddress, Error> {
        let region = self.regions.of(state.user_state());
        self.map_anywhere(
            &region,
            num_pages,
            PAGE_SIZE,
            Source::New,
            state,
            permission,
        )
    }

    /// Maps new pages at an address.
    #[doc(alias = "MapPages")]
    pub fn map_new_at(
        &self,
        address: ProcessAddress,
        num_pages: usize,
        state: State,
        permission: Permission,
    ) -> Result<(), Error> {
        let size = num_pages * PAGE_SIZE;
        self.expect_can_contain(address, size, state)?;
        let mut table = self.lock();
        let common = table.check(address, size, &Expected::FREE)?;
        let mut spare = table.spare_blocks(common.num_blocks)?;
        let mut updater = table.updater();
        let properties = Properties::new(permission, Merging::DISABLE_HEAD);
        table.map_new_pages(&mut updater, address, num_pages, &properties)?;
        table.state.blocks.update(
            &mut spare,
            address,
            num_pages,
            &block(state, permission),
            DisableMerge::NORMAL,
            NO_MERGE_CHANGE,
        );
        Ok(())
    }

    /// Unmaps pages that all have a state.
    #[doc(alias = "UnmapPages")]
    pub fn unmap(
        &self,
        address: ProcessAddress,
        num_pages: usize,
        state: State,
    ) -> Result<(), Error> {
        let size = num_pages * PAGE_SIZE;
        self.expect_contains(address, size)?;
        let mut table = self.lock();
        let expected = Expected::exactly(state).no_attributes();
        let common = table.check(address, size, &expected)?;
        let mut spare = table.spare_blocks(common.num_blocks)?;
        table.updater().unmap(address, num_pages, false)?;
        table.mark_free(&mut spare, address, num_pages);
        Ok(())
    }

    /// Maps the pages of a group at a free place in `region`.
    #[doc(alias = "MapPageGroup")]
    pub fn map_group_in(
        &self,
        region: &Region,
        group: &PageGroup,
        state: State,
        permission: Permission,
    ) -> Result<ProcessAddress, Error> {
        let num_pages = group.num_pages();
        self.expect_fits(region, num_pages, state)?;
        let mut table = self.lock();
        let address = table.find_place(region, num_pages, PAGE_SIZE)?;
        let mut spare = table.spare_blocks(blocks::MAX_SPARE_BLOCKS)?;
        let properties = Properties::new(permission, Merging::DISABLE_HEAD);
        table.map_page_group(&mut table.updater(), address, group, &properties, false)?;
        table.state.blocks.update(
            &mut spare,
            address,
            num_pages,
            &block(state, permission),
            DisableMerge::NORMAL,
            NO_MERGE_CHANGE,
        );
        Ok(address)
    }

    /// Maps the pages of a group at an address.
    #[doc(alias = "MapPageGroup")]
    pub fn map_group(
        &self,
        address: ProcessAddress,
        group: &PageGroup,
        state: State,
        permission: Permission,
    ) -> Result<(), Error> {
        let num_pages = group.num_pages();
        let size = num_pages * PAGE_SIZE;
        self.expect_can_contain(address, size, state)?;
        let mut table = self.lock();
        let common = table.check(address, size, &Expected::FREE)?;
        let mut spare = table.spare_blocks(common.num_blocks)?;
        let mut updater = table.updater();
        if permission.contains(Permission::USER_EXECUTE) {
            cache::invalidate_instructions();
        }
        let properties = Properties::new(permission, Merging::DISABLE_HEAD);
        table.map_page_group(&mut updater, address, group, &properties, false)?;
        table.state.blocks.update(
            &mut spare,
            address,
            num_pages,
            &block(state, permission),
            DisableMerge::NORMAL,
            NO_MERGE_CHANGE,
        );
        Ok(())
    }

    /// Unmaps a range that has a state and exactly the pages of a group.
    #[doc(alias = "UnmapPageGroup")]
    pub fn unmap_group(
        &self,
        address: ProcessAddress,
        group: &PageGroup,
        state: State,
    ) -> Result<(), Error> {
        let num_pages = group.num_pages();
        let size = num_pages * PAGE_SIZE;
        self.expect_can_contain(address, size, state)?;
        let mut table = self.lock();
        let expected = Expected::exactly(state).no_attributes();
        let common = table.check(address, size, &expected)?;
        if !table.has_page_group(group, address, num_pages) {
            return Err(svc::INVALID_CURRENT_MEMORY);
        }
        let mut spare = table.spare_blocks(common.num_blocks)?;
        table.updater().unmap(address, num_pages, false)?;
        if common.permission.contains(Permission::USER_EXECUTE) {
            cache::invalidate_instructions();
        }
        table.mark_free(&mut spare, address, num_pages);
        Ok(())
    }

    /// Returns the pages behind a range, with a reference to each of them.
    #[doc(alias = "MakeAndOpenPageGroup")]
    pub fn open_group(
        &self,
        address: ProcessAddress,
        num_pages: usize,
        expected: &Expected,
    ) -> Result<OpenPages<PageGroup>, Error> {
        let size = num_pages * PAGE_SIZE;
        self.expect_contains(address, size)?;
        let table = self.lock();
        table.check(address, size, &expected.counted())?;
        let mut group = self.new_group();
        table.make_page_group(&mut group, address, num_pages)?;
        Ok(OpenPages::open(group))
    }

    /// Changes what a process can do with its own data.
    pub fn set_memory_permission(
        &self,
        address: ProcessAddress,
        size: usize,
        permission: MemoryPermission,
    ) -> Result<(), Error> {
        let num_pages = size / PAGE_SIZE;
        let mut table = self.lock();
        let expected = Expected::flags(State::CAN_REPROTECT).no_attributes();
        let common = table.check(address, size, &expected)?;
        let permission = Permission::from(permission);
        if common.permission == permission {
            return Ok(());
        }
        let mut spare = table.spare_blocks(common.num_blocks)?;
        let properties = Properties::new(permission, Merging::empty());
        table
            .updater()
            .change(address, num_pages, &properties, Refresh::No, false)?;
        table.state.blocks.update(
            &mut spare,
            address,
            num_pages,
            &block(common.state, permission),
            NO_MERGE_CHANGE,
            NO_MERGE_CHANGE,
        );
        Ok(())
    }

    /// Changes what a process can do with its code. Code that it can write becomes
    /// data.
    ///
    /// # Panics
    ///
    /// Panics if `permission` allows both writing and execution.
    pub fn set_process_memory_permission(
        &self,
        address: ProcessAddress,
        size: usize,
        permission: MemoryPermission,
    ) -> Result<(), Error> {
        let num_pages = size / PAGE_SIZE;
        let mut table = self.lock();
        let expected = Expected::flags(State::IS_CODE).no_attributes();
        let common = table.check(address, size, &expected)?;

        let permission = Permission::from(permission);
        let is_writable = permission.contains(Permission::USER_WRITE);
        let is_executable = permission.contains(Permission::USER_EXECUTE);
        let was_executable = common.permission.contains(Permission::USER_EXECUTE);
        assert!(!(is_writable && is_executable));
        let state = match common.state {
            state if !is_writable => state,
            State::CODE => State::CODE_DATA,
            State::ALIAS_CODE => State::ALIAS_CODE_DATA,
            state => panic!("{state:?} is no code"),
        };
        let mut group = self.new_group();
        if is_executable {
            table.make_page_group(&mut group, address, num_pages)?;
        }
        if common.permission == permission && common.state == state {
            return Ok(());
        }
        let mut spare = table.spare_blocks(common.num_blocks)?;
        let mut updater = table.updater();
        if is_executable {
            // Other cores must see the change of the translation first.
            drop(sched::lock());
            let linear = self.memory.linear();
            for block in group.blocks() {
                cache::store(linear.virtual_address(block.start), block.size());
            }
            cache::invalidate_instructions();
        }
        let refresh = if was_executable {
            Refresh::Yes
        } else {
            Refresh::No
        };
        let properties = Properties::new(permission, Merging::empty());
        updater.change(address, num_pages, &properties, refresh, false)?;
        table.state.blocks.update(
            &mut spare,
            address,
            num_pages,
            &block(state, permission),
            NO_MERGE_CHANGE,
            NO_MERGE_CHANGE,
        );
        if was_executable {
            cache::invalidate_instructions();
        }
        Ok(())
    }

    /// Changes the attributes in `mask` to those in `attribute`.
    pub fn set_memory_attribute(
        &self,
        address: ProcessAddress,
        size: usize,
        mask: Attribute,
        attribute: Attribute,
    ) -> Result<(), Error> {
        const TESTED: Attribute = Attribute::SET_MASK
            .union(Attribute::DEVICE_SHARED)
            .complement();
        debug_assert!(Attribute::SET_MASK.contains(mask));
        let num_pages = size / PAGE_SIZE;
        let mut flags = State::empty();
        if mask.contains(Attribute::UNCACHED) {
            flags |= State::CAN_CHANGE_ATTRIBUTE;
        }
        if mask.contains(Attribute::PERMISSION_LOCKED) {
            flags |= State::CAN_PERMISSION_LOCK;
        }
        let mut table = self.lock();
        let expected = Expected::flags(flags)
            .attribute(TESTED, Attribute::empty())
            .ignoring(TESTED.complement());
        let common = table.check(address, size, &expected)?;
        let mut spare = table.spare_blocks(common.num_blocks)?;
        let mut updater = table.updater();
        if mask.contains(Attribute::UNCACHED) {
            let properties = Properties::new(common.permission, Merging::empty())
                .uncached(attribute.contains(Attribute::UNCACHED));
            updater.change(address, num_pages, &properties, Refresh::AndFlush, false)?;
        }
        table
            .state
            .blocks
            .update_attribute(&mut spare, address, num_pages, mask, attribute);
        Ok(())
    }

    /// Returns the limit that pays for the memory of the process.
    pub(super) fn limit(&self) -> &KRef<ResourceLimit> {
        self.limit.as_ref().expect("a process has a resource limit")
    }

    /// Reserves memory from the limit. That returns nothing if the size is zero.
    pub(super) fn reserve_memory(&self, size: usize) -> Result<Option<Reservation>, Error> {
        if size == 0 {
            return Ok(None);
        }
        let reservation = Reservation::new(self.limit(), Resource::PhysicalMemory, size as i64);
        reservation.map(Some).ok_or(svc::LIMIT_REACHED)
    }

    /// Changes the size of the heap, and returns its start.
    pub fn set_heap_size(&self, size: usize) -> Result<ProcessAddress, Error> {
        let _physical = self.physical.lock();
        let start = self.regions.heap.start;
        let end;
        let new_size;
        {
            let mut table = self.lock();
            if self.is_kernel()
                || size > self.regions.heap.size()
                || size > table.state.max_heap_size
            {
                return Err(svc::OUT_OF_MEMORY);
            }
            end = table.state.heap_end;
            let old_size = end - start;
            if size == old_size {
                return Ok(start);
            }
            if size < old_size {
                table.shrink_heap(size, old_size - size)?;
                return Ok(start);
            }
            new_size = size - old_size;
        }

        let reservation = self.reserve_memory(new_size)?;
        let num_pages = new_size / PAGE_SIZE;
        let pages = self.allocate_pages(num_pages, self.fill.heap)?;

        let mut table = self.lock();
        assert_eq!(table.state.heap_end, end, "the lock keeps the size");
        let common = table.check(end, new_size, &Expected::FREE)?;
        let mut spare = table.spare_blocks(common.num_blocks)?;
        let is_first = end == start;
        let (merging, disable_merge) = if is_first {
            (Merging::DISABLE_HEAD, DisableMerge::NORMAL)
        } else {
            (Merging::empty(), NO_MERGE_CHANGE)
        };
        let properties = Properties::new(Permission::USER_READ_WRITE, merging);
        table
            .updater()
            .map_group(end, pages.group(), num_pages, &properties, false, false)?;
        commit(reservation);
        table.state.blocks.update(
            &mut spare,
            end,
            num_pages,
            &block(State::NORMAL, Permission::USER_READ_WRITE),
            disable_merge,
            NO_MERGE_CHANGE,
        );
        table.state.heap_end = start + size;
        Ok(start)
    }

    /// Sets how large the heap can become.
    pub fn set_max_heap_size(&self, size: usize) {
        debug_assert!(!self.is_kernel());
        self.lock().state.max_heap_size = size;
    }
}

impl LockedTable<'_> {
    fn shrink_heap(&mut self, size: usize, removed: usize) -> Result<(), Error> {
        let address = self.table.regions.heap.start + size;
        let num_pages = removed / PAGE_SIZE;
        let expected = Expected::exactly(State::NORMAL)
            .permission(Permission::all(), Permission::USER_READ_WRITE)
            .no_attributes();
        let common = self.check(address, removed, &expected)?;
        let mut spare = self.spare_blocks(common.num_blocks)?;
        // The updater ends after the memory is released, as the tables do not count.
        let mut updater = self.updater();
        updater.unmap(address, num_pages, false)?;
        self.table
            .limit()
            .release(Resource::PhysicalMemory, removed as i64);
        let clear = if size == 0 {
            DisableMerge::NORMAL
        } else {
            NO_MERGE_CHANGE
        };
        self.state.blocks.update(
            &mut spare,
            address,
            num_pages,
            &blocks::Properties::FREE,
            NO_MERGE_CHANGE,
            clear,
        );
        self.state.heap_end = address;
        Ok(())
    }
}
