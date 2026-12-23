// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the current process can do with the memory of another one, when it debugs
//! it or loads its code.

use ams_kern_arch::user::{self, IoWidth};
use ams_kern_base::cache;
use ams_kern_core::address::{PAGE_SIZE, PhysicalAddress, ProcessAddress};
use ams_kern_core::memory::{Attribute, Permission, State};
use ams_results::{Error, svc};

use super::{Expected, LockedPair, LockedTable, Table};

/// Memory from a pool that the process can write through the caches.
const CACHED: Expected = Expected::flags(State::REFERENCE_COUNTED)
    .permission(Permission::USER_READ_WRITE, Permission::USER_READ_WRITE)
    .attribute(Attribute::UNCACHED, Attribute::empty());

/// The direction of a copy between the current process and a device.
#[derive(Clone, Copy, Debug)]
enum Copy {
    FromDevice(ProcessAddress),
    ToDevice(ProcessAddress),
}

impl LockedTable<'_> {
    /// Returns whether a debugger can access the range although the process itself
    /// may not.
    #[doc(alias = "CanReadWriteDebugMemory")]
    fn is_debuggable(&self, address: ProcessAddress, size: usize, is_production: bool) -> bool {
        let can_debug = Expected::flags(State::CAN_DEBUG);
        let readable = can_debug.permission(
            Permission::NOT_MAPPED | Permission::USER_READ,
            Permission::USER_READ,
        );
        let code = Permission::KERNEL_READ | Permission::USER_EXECUTE;
        let code = can_debug.permission(code, code);
        let is_debug_mode = self.table.memory.settings().is_debug_mode;
        self.check_each(address, size, &readable).is_ok()
            || (is_debug_mode && !is_production && self.check_each(address, size, &code).is_ok())
    }

    /// Checks that the process itself or its debugger can access a range.
    fn expect_access(
        &self,
        address: ProcessAddress,
        size: usize,
        permission: Permission,
        is_production: bool,
    ) -> Result<(), Error> {
        let mask = Permission::NOT_MAPPED | permission;
        let expected = Expected::ANY.permission(mask, permission);
        if self.check_each(address, size, &expected).is_ok()
            || self.is_debuggable(address, size, is_production)
        {
            Ok(())
        } else {
            Err(svc::INVALID_CURRENT_MEMORY)
        }
    }

    /// Copies between a device and the current process, whose table this is. The
    /// device is mapped for that time.
    #[doc(alias = "ReadIoMemoryImpl", alias = "WriteIoMemoryImpl")]
    fn copy_device(
        &self,
        physical: PhysicalAddress,
        size: usize,
        copy: Copy,
        state: State,
    ) -> Result<(), Error> {
        let start = physical.align_down(PAGE_SIZE);
        let map_size = (physical + size).align_up(PAGE_SIZE) - start;
        let permission = match copy {
            Copy::FromDevice(_) => Permission::USER_READ,
            Copy::ToDevice(_) => Permission::USER_READ_WRITE,
        };
        let mut updater = self.updater();
        let mapping = self.map_device(&mut updater, start, map_size, state, permission)?;
        let device = mapping + (physical - start);
        let width = IoWidth::for_range(device.get(), size);
        let result = match copy {
            Copy::FromDevice(to) => user::read_io(to, device, size, width),
            Copy::ToDevice(from) => user::write_io(device, from, size, width),
        };
        updater
            .unmap(mapping, map_size / PAGE_SIZE, true)
            .expect("the pages are in the table");
        result.map_err(|_| svc::INVALID_POINTER)
    }
}

impl Table {
    /// Forgets what the caches have for memory of another process.
    #[doc(alias = "InvalidateProcessDataCache")]
    pub fn invalidate_cache(&self, address: ProcessAddress, size: usize) -> Result<(), Error> {
        self.expect_contains(address, size)?;
        let table = self.lock();
        table.check_each(address, size, &CACHED)?;
        table.copy_parts(address, size, |linear, start, _, size| {
            linear.invalidate_cache(start, size);
            Ok(())
        })
    }

    /// Forgets what the caches have for memory of the current process, whose table
    /// this must be.
    #[doc(alias = "InvalidateCurrentProcessDataCache")]
    pub fn invalidate_current_cache(
        &self,
        address: ProcessAddress,
        size: usize,
    ) -> Result<(), Error> {
        self.expect_contains(address, size)?;
        let table = self.lock();
        table.check_each(address, size, &CACHED)?;
        cache::invalidate_process(address, size).map_err(|_| svc::INVALID_CURRENT_MEMORY)
    }

    /// Copies memory of this process to its debugger, the current process.
    ///
    /// Even in debug mode, a debugger cannot read all code if `is_production` is
    /// set.
    #[doc(alias = "ReadDebugMemory")]
    pub fn read_for_debugger(
        &self,
        to: ProcessAddress,
        from: ProcessAddress,
        size: usize,
        is_production: bool,
    ) -> Result<(), Error> {
        self.expect_contains(from, size)?;
        let table = self.lock();
        table.expect_access(from, size, Permission::USER_READ, is_production)?;
        table.copy_parts(from, size, |linear, from, offset, size| {
            cache::flush(linear.virtual_address(from), size);
            linear
                .write_user(to + offset, from, size)
                .map_err(|_| svc::INVALID_POINTER)
        })
    }

    /// Changes memory of this process for its debugger, the current process.
    #[doc(alias = "WriteDebugMemory")]
    pub fn write_for_debugger(
        &self,
        to: ProcessAddress,
        from: ProcessAddress,
        size: usize,
    ) -> Result<(), Error> {
        self.expect_contains(to, size)?;
        let table = self.lock();
        table.expect_access(to, size, Permission::USER_READ_WRITE, false)?;
        table.copy_parts(to, size, |linear, to, offset, size| {
            linear
                .read_user(to, from + offset, size)
                .map_err(|_| svc::INVALID_CURRENT_MEMORY)?;
            cache::store(linear.virtual_address(to), size);
            Ok(())
        })?;
        // The memory can have code.
        cache::invalidate_instructions();
        Ok(())
    }

    /// Reads registers that this process has mapped with `state` for its debugger.
    /// `current` is the table of the current process.
    #[doc(alias = "ReadDebugIoMemory")]
    pub fn read_io_for_debugger(
        &self,
        current: &Self,
        to: ProcessAddress,
        from: ProcessAddress,
        size: usize,
        state: State,
    ) -> Result<(), Error> {
        self.copy_io_for_debugger(current, from, size, Copy::FromDevice(to), state)
    }

    /// Writes registers that this process has mapped with `state` for its debugger.
    /// `current` is the table of the current process.
    #[doc(alias = "WriteDebugIoMemory")]
    pub fn write_io_for_debugger(
        &self,
        current: &Self,
        to: ProcessAddress,
        from: ProcessAddress,
        size: usize,
        state: State,
    ) -> Result<(), Error> {
        self.copy_io_for_debugger(current, to, size, Copy::ToDevice(from), state)
    }

    fn copy_io_for_debugger(
        &self,
        current: &Self,
        address: ProcessAddress,
        size: usize,
        copy: Copy,
        state: State,
    ) -> Result<(), Error> {
        self.expect_contains(address, size)?;
        let tables = LockedPair::new(self, current);
        let permission = match copy {
            Copy::FromDevice(_) => Permission::USER_READ,
            Copy::ToDevice(_) => Permission::USER_READ_WRITE,
        };
        let expected = Expected::exactly(state).permission(permission, permission);
        tables.first.check_each(address, size, &expected)?;
        let mut offset = 0;
        while offset < size {
            let next = address + offset;
            let physical = tables.first.physical_address(next);
            let physical = physical.expect("the device is mapped");
            let part = (size - offset).min(PAGE_SIZE - next.offset_in(PAGE_SIZE));
            let copy = match copy {
                Copy::FromDevice(to) => Copy::FromDevice(to + offset),
                Copy::ToDevice(from) => Copy::ToDevice(from + offset),
            };
            tables.second().copy_device(physical, part, copy, state)?;
            offset += part;
        }
        Ok(())
    }
}
