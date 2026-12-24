// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Memory that a process gives away for some time.
//!
//! The process keeps the range, but cannot use or change it until the lock ends.

use ams_kern_core::address::{PAGE_SIZE, PhysicalAddress, ProcessAddress};
use ams_kern_core::memory::{Attribute, DisableMerge, Permission, State};
use ams_results::{Error, svc};
use ams_svc::MemoryPermission;

use super::update::{Merging, Properties, Refresh};
use super::{Expected, LockedTable, Table};
use crate::blocks;
use crate::pages::group::{OpenPages, PageGroup};

/// Only the kernel can use the memory.
const KERNEL_ONLY: Permission = Permission::KERNEL_READ_WRITE.union(Permission::NOT_MAPPED);

impl LockedTable<'_> {
    /// Returns the pages behind a range, with a reference to each of them.
    fn open_pages(
        &self,
        address: ProcessAddress,
        num_pages: usize,
    ) -> Result<OpenPages<PageGroup>, Error> {
        let mut group = self.table.new_group();
        self.make_page_group(&mut group, address, num_pages)?;
        Ok(OpenPages::open(group))
    }
}

impl Table {
    /// Returns the page behind an address that the process can read and write. It
    /// stays allocated as long as the result exists.
    #[doc(alias = "MakeAndOpenPageGroup")]
    pub fn open_page(&self, address: ProcessAddress) -> Result<OpenPages<PageGroup>, Error> {
        let address = address.align_down(PAGE_SIZE);
        self.expect_contains(address, PAGE_SIZE)?;
        let permission = Permission::USER_READ_WRITE;
        let expected = Expected::flags(State::REFERENCE_COUNTED).permission(permission, permission);
        let table = self.lock();
        table.check(address, PAGE_SIZE, &expected)?;
        table.open_pages(address, 1)
    }

    /// Locks a range that the process can read and write, and leaves it only
    /// `permission`. `get_pages` returns what the caller wants to know about it.
    #[doc(alias = "LockMemoryAndOpen")]
    fn lock_memory<T>(
        &self,
        address: ProcessAddress,
        size: usize,
        flag: State,
        permission: Permission,
        get_pages: impl FnOnce(&LockedTable<'_>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let num_pages = size / PAGE_SIZE;
        self.expect_contains(address, size)?;
        let mut table = self.lock();
        let expected = Expected::flags(flag)
            .counted()
            .permission(Permission::all(), Permission::USER_READ_WRITE)
            .no_attributes();
        let common = table.check(address, size, &expected)?;
        let pages = get_pages(&table)?;
        let mut spare = table.spare_blocks(common.num_blocks)?;
        if permission != common.permission {
            let properties = Properties::new(permission, Merging::DISABLE_HEAD_BODY_TAIL);
            table
                .updater()
                .change(address, num_pages, &properties, Refresh::No, false)?;
        }
        table.state.blocks.update(
            &mut spare,
            address,
            num_pages,
            &blocks::Properties {
                state: common.state,
                permission,
                attribute: Attribute::LOCKED,
            },
            DisableMerge::LOCKED,
            DisableMerge::empty(),
        );
        Ok(pages)
    }

    /// Reverses [`Table::lock_memory`]. The range must still have the pages of the
    /// group.
    fn unlock_memory(
        &self,
        address: ProcessAddress,
        size: usize,
        flag: State,
        group: Option<&PageGroup>,
    ) -> Result<(), Error> {
        let num_pages = size / PAGE_SIZE;
        self.expect_contains(address, size)?;
        let mut table = self.lock();
        let expected = Expected::flags(flag)
            .counted()
            .attribute(Attribute::all(), Attribute::LOCKED);
        let common = table.check(address, size, &expected)?;
        if group.is_some_and(|group| !table.has_page_group(group, address, num_pages)) {
            return Err(svc::INVALID_MEMORY_REGION);
        }
        let mut spare = table.spare_blocks(common.num_blocks)?;
        let permission = Permission::USER_READ_WRITE;
        if permission != common.permission {
            let merging = Merging::ENABLE_AND_MERGE_HEAD_BODY_TAIL;
            let properties = Properties::new(permission, merging);
            table
                .updater()
                .change(address, num_pages, &properties, Refresh::No, false)?;
        }
        table.state.blocks.update(
            &mut spare,
            address,
            num_pages,
            &blocks::Properties {
                state: common.state,
                permission,
                attribute: Attribute::empty(),
            },
            DisableMerge::empty(),
            DisableMerge::LOCKED,
        );
        Ok(())
    }

    /// Locks a buffer for a message, and returns its first physical address.
    #[doc(alias = "LockForIpcUserBuffer")]
    pub fn lock_for_message(
        &self,
        address: ProcessAddress,
        size: usize,
    ) -> Result<PhysicalAddress, Error> {
        let flag = State::CAN_IPC_USER_BUFFER;
        self.lock_memory(address, size, flag, KERNEL_ONLY, |table| {
            let physical = table.physical_address(address);
            Ok(physical.expect("such memory has pages"))
        })
    }

    #[doc(alias = "UnlockForIpcUserBuffer")]
    pub fn unlock_for_message(&self, address: ProcessAddress, size: usize) -> Result<(), Error> {
        self.unlock_memory(address, size, State::CAN_IPC_USER_BUFFER, None)
    }

    /// Locks memory that another process can map. This one only keeps
    /// `permission`.
    #[doc(alias = "LockForTransferMemory")]
    pub fn lock_for_transfer_memory(
        &self,
        address: ProcessAddress,
        size: usize,
        permission: MemoryPermission,
    ) -> Result<OpenPages<PageGroup>, Error> {
        let flag = State::CAN_TRANSFER;
        self.lock_memory(address, size, flag, permission.into(), |table| {
            table.open_pages(address, size / PAGE_SIZE)
        })
    }

    #[doc(alias = "UnlockForTransferMemory")]
    pub fn unlock_for_transfer_memory(
        &self,
        address: ProcessAddress,
        size: usize,
        group: &PageGroup,
    ) -> Result<(), Error> {
        self.unlock_memory(address, size, State::CAN_TRANSFER, Some(group))
    }

    /// Locks memory that will be mapped as code.
    #[doc(alias = "LockForCodeMemory")]
    pub fn lock_for_code_memory(
        &self,
        address: ProcessAddress,
        size: usize,
    ) -> Result<OpenPages<PageGroup>, Error> {
        let flag = State::CAN_CODE_MEMORY;
        self.lock_memory(address, size, flag, KERNEL_ONLY, |table| {
            table.open_pages(address, size / PAGE_SIZE)
        })
    }

    #[doc(alias = "UnlockForCodeMemory")]
    pub fn unlock_for_code_memory(
        &self,
        address: ProcessAddress,
        size: usize,
        group: &PageGroup,
    ) -> Result<(), Error> {
        self.unlock_memory(address, size, State::CAN_CODE_MEMORY, Some(group))
    }
}
