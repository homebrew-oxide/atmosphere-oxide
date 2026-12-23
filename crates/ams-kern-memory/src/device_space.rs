// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Address spaces of devices.
//!
//! This has the order of steps that keeps a process from getting memory back while a
//! device can still use it. The entries for the devices themselves are behind the
//! trait [`DeviceTable`].

#![forbid(unsafe_code)]

use ams_kern_base::mutex::LightMutex;
use ams_kern_core::address::ProcessAddress;
use ams_results::{Error, svc};
use ams_svc::{
    DeviceName, MapDeviceAddressSpaceFlag, MapDeviceAddressSpaceOption, MemoryPermission,
};

use crate::tables::Table;

/// The entries that translate the addresses of devices.
#[doc(alias = "KDevicePageTable")]
pub trait DeviceTable {
    /// Lets a device use the entries. `start` and `size` are those of the address
    /// space.
    fn attach(&mut self, device: DeviceName, start: u64, size: u64) -> Result<(), Error>;

    fn detach(&mut self, device: DeviceName) -> Result<(), Error>;

    /// Maps a range of a process, and nothing after an error. The range is already
    /// shared.
    fn map(
        &mut self,
        table: &Table,
        address: ProcessAddress,
        size: usize,
        device_address: u64,
        permission: MemoryPermission,
        is_aligned: bool,
    ) -> Result<(), Error>;

    /// Removes the entries of a range, if they are for the same memory that the
    /// process has.
    fn unmap(
        &mut self,
        table: &Table,
        address: ProcessAddress,
        size: usize,
        device_address: u64,
    ) -> Result<(), Error>;

    /// Removes the entries that a [`DeviceTable::map`] has just made.
    fn undo_map(&mut self, device_address: u64, size: usize);
}

/// Addresses for devices, with the memory of processes behind them.
#[derive(Debug)]
#[doc(alias = "KDeviceAddressSpace")]
pub struct DeviceAddressSpace<T> {
    table: LightMutex<T>,
    start: u64,
    size: u64,
}

impl<T: DeviceTable> DeviceAddressSpace<T> {
    pub const fn new(table: T, start: u64, size: u64) -> Self {
        Self {
            table: LightMutex::new(table),
            start,
            size,
        }
    }

    /// Returns the entries, for the end of the address space.
    pub fn table_mut(&mut self) -> &mut T {
        self.table.get_mut()
    }

    pub fn attach(&self, device: DeviceName) -> Result<(), Error> {
        self.table.lock().attach(device, self.start, self.size)
    }

    pub fn detach(&self, device: DeviceName) -> Result<(), Error> {
        self.table.lock().detach(device)
    }

    fn expect_contains(&self, address: u64, size: usize) -> Result<(), Error> {
        let rest = address
            .checked_sub(self.start)
            .and_then(|offset| self.size.checked_sub(offset));
        if rest.is_some_and(|rest| size as u64 <= rest) {
            Ok(())
        } else {
            Err(svc::INVALID_CURRENT_MEMORY)
        }
    }

    /// Maps a range of a process. With `is_aligned`, the memory must be of a kind
    /// that allows large entries.
    #[doc(alias = "MapByForce")]
    #[doc(alias = "MapAligned")]
    pub fn map(
        &self,
        table: &Table,
        address: ProcessAddress,
        size: usize,
        device_address: u64,
        option: MapDeviceAddressSpaceOption,
        is_aligned: bool,
    ) -> Result<(), Error> {
        self.expect_contains(device_address, size)?;
        if option.flags() != MapDeviceAddressSpaceFlag::empty() || option.reserved() != 0 {
            return Err(svc::INVALID_ENUM_VALUE);
        }
        let permission = option.permission();
        let mut entries = self.table.lock();
        let _devices = table.lock_device_maps();
        let is_io = table.share_with_device(address, size, permission, is_aligned, true)?;
        debug_assert!(!is_io, "registers have no reference counts");
        entries
            .map(table, address, size, device_address, permission, is_aligned)
            .and_then(|()| {
                table
                    .end_device_map(address, size)
                    .inspect_err(|_| entries.undo_map(device_address, size))
            })
            .inspect_err(|_| {
                table
                    .unshare_with_device(address, size)
                    .expect("the range is shared");
            })
    }

    /// Ends the use of a range. The process must have the same memory there as when
    /// it was mapped.
    pub fn unmap(
        &self,
        table: &Table,
        address: ProcessAddress,
        size: usize,
        device_address: u64,
    ) -> Result<(), Error> {
        self.expect_contains(device_address, size)?;
        let mut entries = self.table.lock();
        let _devices = table.lock_device_maps();
        table.begin_device_unmap(address, size, true)?;
        entries
            .unmap(table, address, size, device_address)
            .inspect_err(|_| {
                table
                    .end_device_map(address, size)
                    .expect("the range is shared");
            })?;
        table
            .unshare_with_device(address, size)
            .expect("the range is shared");
        Ok(())
    }
}
