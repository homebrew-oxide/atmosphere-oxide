// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Memory of a process at a second place in the same address space.
//!
//! While the second place exists, the process cannot use the first one.

use ams_kern_base::cache;
use ams_kern_core::address::{PAGE_SIZE, ProcessAddress};
use ams_kern_core::memory::{Attribute, DisableMerge, Permission, State};
use ams_results::{Error, svc};

use super::mapping::{NO_MERGE_CHANGE, block};
use super::update::{Merging, Properties, Refresh, Updater};
use super::{Expected, LockedTable, Table};
use crate::blocks;
use crate::pages::group::PageGroup;

/// What the process keeps at the first place.
const HIDDEN: Permission = Permission::KERNEL_READ.union(Permission::NOT_MAPPED);

impl LockedTable<'_> {
    /// Moves the use of a range that can be read and written to a free one.
    fn move_to_alias(
        &mut self,
        to: ProcessAddress,
        from: ProcessAddress,
        size: usize,
        expected: &Expected,
        new: &blocks::Properties,
    ) -> Result<(), Error> {
        let num_pages = size / PAGE_SIZE;
        let expected = expected
            .permission(Permission::all(), Permission::USER_READ_WRITE)
            .no_attributes();
        let source = self.check(from, size, &expected)?;
        let target = self.check(to, size, &Expected::FREE)?;
        let mut spare_source = self.spare_blocks(source.num_blocks)?;
        let mut spare_target = self.spare_blocks(target.num_blocks)?;
        let mut group = self.table.new_group();
        self.make_page_group(&mut group, from, num_pages)?;

        let mut updater = self.updater();
        let properties = Properties::new(HIDDEN, Merging::DISABLE_HEAD_BODY_TAIL);
        updater.change(from, num_pages, &properties, Refresh::No, false)?;
        let properties = Properties::new(new.permission, Merging::DISABLE_HEAD);
        self.map_page_group(&mut updater, to, &group, &properties, false)
            .inspect_err(|_| {
                let old = Permission::USER_READ_WRITE;
                let properties = Properties::new(old, Merging::ENABLE_HEAD_BODY_TAIL);
                updater
                    .change(from, num_pages, &properties, Refresh::No, true)
                    .expect("the pages are separate already");
            })?;

        self.state.blocks.update(
            &mut spare_source,
            from,
            num_pages,
            &blocks::Properties {
                state: source.state,
                permission: HIDDEN,
                attribute: Attribute::LOCKED,
            },
            DisableMerge::LOCKED,
            NO_MERGE_CHANGE,
        );
        self.state.blocks.update(
            &mut spare_target,
            to,
            num_pages,
            new,
            DisableMerge::NORMAL,
            NO_MERGE_CHANGE,
        );
        Ok(())
    }

    /// Removes the second place, and lets the process use the first one again.
    /// `spare` is for the blocks of the first and then of the second place.
    fn remove_alias(
        &mut self,
        alias: ProcessAddress,
        original: ProcessAddress,
        group: &PageGroup,
        state: State,
        spare: [&mut blocks::SpareBlocks<'_>; 2],
    ) -> Result<(), Error> {
        let num_pages = group.num_pages();
        let mut updater = self.updater();
        updater.unmap(alias, num_pages, false)?;
        let permission = Permission::USER_READ_WRITE;
        let merging = Merging::ENABLE_AND_MERGE_HEAD_BODY_TAIL;
        let properties = Properties::new(permission, merging);
        updater
            .change(original, num_pages, &properties, Refresh::No, false)
            .inspect_err(|_| self.map_again(&mut updater, alias, group))?;
        let [spare_original, spare_alias] = spare;
        self.state.blocks.update(
            spare_original,
            original,
            num_pages,
            &block(state, permission),
            NO_MERGE_CHANGE,
            DisableMerge::LOCKED,
        );
        self.mark_free(spare_alias, alias, num_pages);
        Ok(())
    }

    /// Maps pages again after an operation has failed. The blocks still say how.
    #[doc(alias = "RemapPageGroup")]
    fn map_again(&self, updater: &mut Updater<'_>, address: ProcessAddress, group: &PageGroup) {
        let end = address + group.num_pages() * PAGE_SIZE;
        let mut pages = group.blocks();
        let mut rest = pages.next();
        for block in self.blocks_in(address, end - address) {
            let mut next = block.address.max(address);
            let block_end = block.end_address().min(end);
            let is_separate =
                block.address >= address && block.disable_merge.contains(DisableMerge::NORMAL);
            let merging = if is_separate {
                Merging::DISABLE_HEAD
            } else {
                Merging::empty()
            };
            let properties = Properties::new(block.permission, merging);
            while next < block_end {
                let range = rest.as_mut().expect("the group has all pages");
                let count = range.num_pages.min((block_end - next) / PAGE_SIZE);
                updater
                    .map(next, range.start, count, &properties, true)
                    .expect("the tables of the mapping can be used again");
                next += count * PAGE_SIZE;
                range.start += count * PAGE_SIZE;
                range.num_pages -= count;
                if range.num_pages == 0 {
                    rest = pages.next();
                }
            }
        }
        assert_eq!(rest, None, "the group has only these pages");
    }
}

impl Table {
    /// Maps memory of the process as a stack.
    #[doc(alias = "MapMemory")]
    pub fn map_stack(
        &self,
        to: ProcessAddress,
        from: ProcessAddress,
        size: usize,
    ) -> Result<(), Error> {
        let expected = Expected::flags(State::CAN_ALIAS);
        let new = block(State::STACK, Permission::USER_READ_WRITE);
        self.lock().move_to_alias(to, from, size, &expected, &new)
    }

    /// Reverses [`Table::map_stack`].
    #[doc(alias = "UnmapMemory")]
    pub fn unmap_stack(
        &self,
        stack: ProcessAddress,
        original: ProcessAddress,
        size: usize,
    ) -> Result<(), Error> {
        let mut table = self.lock();
        let expected = Expected::flags(State::CAN_ALIAS)
            .permission(Permission::all(), HIDDEN)
            .attribute(Attribute::all(), Attribute::LOCKED);
        let source = table.check(original, size, &expected)?;
        let expected = Expected::exactly(State::STACK).no_attributes();
        let target = table.check(stack, size, &expected)?;
        let mut spare_original = table.spare_blocks(source.num_blocks)?;
        let mut spare_stack = table.spare_blocks(target.num_blocks)?;
        let group = table.alias_group(stack, original, size)?;
        let spare = [&mut spare_original, &mut spare_stack];
        table.remove_alias(stack, original, &group, source.state, spare)
    }

    /// Maps memory of the heap as code, which the process cannot use yet.
    #[doc(alias = "MapCodeMemory")]
    pub fn map_code(
        &self,
        to: ProcessAddress,
        from: ProcessAddress,
        size: usize,
    ) -> Result<(), Error> {
        self.expect_can_have_code(to, size)?;
        let expected = Expected::exactly(State::NORMAL);
        let new = block(State::ALIAS_CODE, HIDDEN);
        self.lock().move_to_alias(to, from, size, &expected, &new)
    }

    /// Reverses [`Table::map_code`].
    #[doc(alias = "UnmapCodeMemory")]
    pub fn unmap_code(
        &self,
        code: ProcessAddress,
        original: ProcessAddress,
        size: usize,
    ) -> Result<(), Error> {
        self.expect_can_have_code(code, size)?;
        let mut table = self.lock();
        let expected =
            Expected::exactly(State::NORMAL).attribute(Attribute::all(), Attribute::LOCKED);
        let source = table.check(original, size, &expected)?;
        let expected = Expected::flags(State::CAN_CODE_ALIAS)
            .attribute(!Attribute::PERMISSION_LOCKED, Attribute::empty());
        let num_blocks = table.check_each(code, size, &expected)?;
        let has_code = table
            .blocks_in(code, size)
            .any(|block| block.state.contains(State::IS_CODE));
        let group = table.alias_group(code, original, size)?;
        let mut spare_original = table.spare_blocks(source.num_blocks)?;
        let mut spare_code = table.spare_blocks(num_blocks)?;
        let spare = [&mut spare_original, &mut spare_code];
        table.remove_alias(code, original, &group, State::NORMAL, spare)?;
        if has_code {
            cache::invalidate_instructions();
        }
        Ok(())
    }

    fn expect_can_have_code(&self, address: ProcessAddress, size: usize) -> Result<(), Error> {
        if self.can_contain(address, size, State::ALIAS_CODE.user_state()) {
            Ok(())
        } else {
            Err(svc::INVALID_MEMORY_REGION)
        }
    }
}

impl LockedTable<'_> {
    /// Returns the pages of an alias, which must be those of the original.
    fn alias_group(
        &self,
        alias: ProcessAddress,
        original: ProcessAddress,
        size: usize,
    ) -> Result<PageGroup, Error> {
        let num_pages = size / PAGE_SIZE;
        let mut group = self.table.new_group();
        self.make_page_group(&mut group, alias, num_pages)?;
        if self.has_page_group(&group, original, num_pages) {
            Ok(group)
        } else {
            Err(svc::INVALID_MEMORY_REGION)
        }
    }
}
