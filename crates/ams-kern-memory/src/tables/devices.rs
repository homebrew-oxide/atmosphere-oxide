// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Memory of a process that devices use.
//!
//! A device has an address space of its own. To map memory there, the caller first
//! [shares](Table::share_with_device) the range, which keeps the process from
//! giving it back. The entries for the device come after that, and in the end the
//! caller tells that [they are complete](Table::end_device_map).

use ams_kern_base::mutex::LightMutexGuard;
use ams_kern_core::address::{PAGE_SIZE, PhysicalAddress, ProcessAddress};
use ams_kern_core::memory::{Attribute, Permission, State};
use ams_results::{Error, svc};
use ams_svc::{MemoryPermission, MemoryState};

use super::{Expected, LockedTable, Table};
use crate::blocks::{LockFunction, MemoryBlock};
use crate::pages::group::{OpenRange, PageRange};

/// Physical memory behind a part of an address space. Its pages stay in use until
/// this is dropped, if they are from a pool.
#[derive(Debug)]
#[doc(alias = "KPageTableBase::MemoryRange")]
pub struct MemoryRange {
    start: PhysicalAddress,
    size: usize,
    pages: Option<OpenRange>,
}

impl MemoryRange {
    #[doc(alias = "GetAddress")]
    pub fn start(&self) -> PhysicalAddress {
        self.start
    }

    pub fn size(&self) -> usize {
        self.size
    }

    /// Returns whether the memory is from a pool.
    #[doc(alias = "IsHeap")]
    pub fn is_counted(&self) -> bool {
        self.pages.is_some()
    }
}

/// What memory must be like that a device already uses.
const SHARED: Expected = Expected::flags(State::CAN_DEVICE_MAP).attribute(
    Attribute::DEVICE_SHARED.union(Attribute::LOCKED),
    Attribute::DEVICE_SHARED,
);

const fn map_flag(is_aligned: bool) -> State {
    if is_aligned {
        State::CAN_ALIGNED_DEVICE_MAP
    } else {
        State::CAN_DEVICE_MAP
    }
}

impl LockedTable<'_> {
    /// Returns the start of a range, as far as it has no gap in physical memory.
    #[doc(alias = "GetContiguousMemoryRangeWithState")]
    fn open_range(
        &self,
        address: ProcessAddress,
        size: usize,
        expected: &Expected,
    ) -> Result<MemoryRange, Error> {
        let all = self.table.regions.all;
        self.table.expect_contains(address, 1)?;
        let size = size.min(all.end - address);
        let run = self.runs(address, size).next();
        let run = run.ok_or(svc::INVALID_CURRENT_MEMORY)?;
        let start = run.start.ok_or(svc::INVALID_CURRENT_MEMORY)?;
        let size = run.size;
        let is_counted = self.check_each(address, size, &expected.counted()).is_ok();
        if !is_counted {
            self.check_each(address, size, &expected.not_counted())?;
        }
        let pages = is_counted.then(|| {
            let num_pages = size / PAGE_SIZE;
            OpenRange::open(self.table.memory, PageRange { start, num_pages })
        });
        Ok(MemoryRange { start, size, pages })
    }

    fn update_device_lock(
        &mut self,
        address: ProcessAddress,
        size: usize,
        num_blocks: usize,
        lock: LockFunction,
    ) -> Result<(), Error> {
        let mut spare = self.spare_blocks(num_blocks)?;
        let num_pages = size / PAGE_SIZE;
        let none = Permission::empty();
        self.state
            .blocks
            .update_lock(&mut spare, address, num_pages, lock, none);
        Ok(())
    }
}

impl Table {
    /// Keeps other threads from changing which devices use the memory.
    #[doc(alias = "AcquireDeviceMapLock")]
    pub fn lock_device_maps(&self) -> LightMutexGuard<'_, ()> {
        self.devices.lock()
    }

    /// Shares a range with one more device. Returns whether it has registers of
    /// another device.
    ///
    /// A device only gets memory that the process can execute after
    /// [`ProcessPageTable::share_code_with_devices`](super::ProcessPageTable::share_code_with_devices).
    #[doc(alias = "LockForMapDeviceAddressSpace")]
    pub fn share_with_device(
        &self,
        address: ProcessAddress,
        size: usize,
        permission: MemoryPermission,
        is_aligned: bool,
        must_be_counted: bool,
    ) -> Result<bool, Error> {
        self.expect_contains(address, size)?;
        let mut table = self.lock();
        let permission = Permission::from(permission);
        let mask = if self.shares_code_with_devices {
            permission
        } else {
            permission | Permission::USER_EXECUTE
        };
        let locks = Attribute::IPC_LOCKED | Attribute::LOCKED;
        let expected = Expected::flags(map_flag(is_aligned))
            .counted_if(must_be_counted)
            .permission(mask, permission)
            .attribute(locks, Attribute::empty())
            .ignoring(Attribute::DEVICE_SHARED);
        let common = table.check(address, size, &expected)?;
        let lock = MemoryBlock::share_with_device;
        table.update_device_lock(address, size, common.num_blocks, lock)?;
        Ok(common.state.user_state() == MemoryState::IO)
    }

    /// Prepares the end of the use by a device, before its entries are removed.
    #[doc(alias = "LockForUnmapDeviceAddressSpace")]
    pub fn begin_device_unmap(
        &self,
        address: ProcessAddress,
        size: usize,
        must_be_counted: bool,
    ) -> Result<(), Error> {
        self.expect_contains(address, size)?;
        let mut table = self.lock();
        let expected = SHARED.counted_if(must_be_counted);
        let num_blocks = table.check_each(address, size, &expected)?;
        let lock = if self.merges_for_devices {
            MemoryBlock::keep_device
        } else {
            MemoryBlock::keep_device_right
        };
        table.update_device_lock(address, size, num_blocks, lock)
    }

    /// Ends the use of a range by a device.
    #[doc(alias = "UnlockForDeviceAddressSpace")]
    pub fn unshare_with_device(&self, address: ProcessAddress, size: usize) -> Result<(), Error> {
        self.expect_contains(address, size)?;
        let mut table = self.lock();
        let num_blocks = table.check_each(address, size, &SHARED)?;
        let lock = MemoryBlock::unshare_with_device;
        table.update_device_lock(address, size, num_blocks, lock)
    }

    /// Tells that all entries of a device for a range are there. This also undoes
    /// [`Table::begin_device_unmap`].
    #[doc(alias = "UnlockForDeviceAddressSpacePartialMap")]
    pub fn end_device_map(&self, address: ProcessAddress, size: usize) -> Result<(), Error> {
        self.expect_contains(address, size)?;
        let mut table = self.lock();
        let num_blocks = table.check_each(address, size, &SHARED)?;
        let lock = if self.merges_for_devices {
            MemoryBlock::release_device
        } else {
            MemoryBlock::release_device_right
        };
        table.update_device_lock(address, size, num_blocks, lock)
    }

    /// Returns the first part of a range that a device will get.
    #[doc(alias = "OpenMemoryRangeForMapDeviceAddressSpace")]
    pub fn open_range_for_device_map(
        &self,
        address: ProcessAddress,
        size: usize,
        permission: MemoryPermission,
        is_aligned: bool,
    ) -> Result<MemoryRange, Error> {
        let permission = Permission::from(permission);
        let locks = Attribute::IPC_LOCKED | Attribute::LOCKED;
        let expected = Expected::flags(map_flag(is_aligned))
            .permission(permission, permission)
            .attribute(locks, Attribute::empty());
        self.lock().open_range(address, size, &expected)
    }

    /// Returns the first part of a range that a device has.
    #[doc(alias = "OpenMemoryRangeForUnmapDeviceAddressSpace")]
    pub fn open_range_for_device_unmap(
        &self,
        address: ProcessAddress,
        size: usize,
    ) -> Result<MemoryRange, Error> {
        self.lock().open_range(address, size, &SHARED)
    }

    /// Returns the first part of a range whose cache entries will be written back.
    #[doc(alias = "OpenMemoryRangeForProcessCacheOperation")]
    pub fn open_range_for_cache(
        &self,
        address: ProcessAddress,
        size: usize,
    ) -> Result<MemoryRange, Error> {
        let expected = Expected::flags(State::REFERENCE_COUNTED)
            .permission(Permission::USER_READ, Permission::USER_READ)
            .attribute(Attribute::UNCACHED, Attribute::empty());
        self.lock().open_range(address, size, &expected)
    }
}
