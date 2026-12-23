// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Copies from and to the memory of any process.
//!
//! The kernel reaches the memory of this table at its physical address. The other
//! side is memory of the current process, of the kernel, or of a second table. All
//! of them stop at the first part that cannot be copied, and keep what is already
//! there.

use core::sync::atomic::AtomicU32;

use ams_kern_core::address::{PhysicalAddress, ProcessAddress};
use ams_kern_core::memory::Attribute;
use ams_results::{Error, svc};

use super::{Expected, LockedPair, LockedTable, Table};
use crate::linear::LinearMap;

impl Expected {
    /// Also expects that the caches are used, as the kernel does the same.
    const fn cached(self) -> Self {
        let (mask, attribute) = self.attribute;
        self.attribute(mask.union(Attribute::UNCACHED), attribute)
    }
}

impl LockedTable<'_> {
    /// Calls `copy` with each part of a range, and where it starts in the range.
    pub(super) fn copy_parts(
        &self,
        address: ProcessAddress,
        size: usize,
        mut copy: impl FnMut(&LinearMap, PhysicalAddress, usize, usize) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let linear = self.table.memory.linear();
        let mut offset = 0;
        for run in self.runs(address, size) {
            let start = run.start.filter(|start| linear.contains(*start, run.size));
            let start = start.ok_or(svc::INVALID_CURRENT_MEMORY)?;
            copy(linear, start, offset, run.size)?;
            offset += run.size;
        }
        Ok(())
    }
}

impl Table {
    fn expect_safe_pointer(&self, address: ProcessAddress, size: usize) -> Result<(), Error> {
        if self.is_safe_user_pointer(address, size) {
            Ok(())
        } else {
            Err(svc::INVALID_CURRENT_MEMORY)
        }
    }

    /// Copies from this table to memory of the current process.
    #[doc(alias = "CopyMemoryFromLinearToUser")]
    pub fn copy_to_current(
        &self,
        to: ProcessAddress,
        from: ProcessAddress,
        size: usize,
        expected: &Expected,
    ) -> Result<(), Error> {
        self.expect_safe_pointer(from, size)?;
        let table = self.lock();
        table.check_each(from, size, &expected.cached())?;
        table.copy_parts(from, size, |linear, from, offset, size| {
            linear
                .write_user(to + offset, from, size)
                .map_err(|_| svc::INVALID_CURRENT_MEMORY)
        })
    }

    /// Copies from memory of the current process to this table.
    #[doc(alias = "CopyMemoryFromUserToLinear")]
    pub fn copy_from_current(
        &self,
        to: ProcessAddress,
        from: ProcessAddress,
        size: usize,
        expected: &Expected,
    ) -> Result<(), Error> {
        self.expect_safe_pointer(to, size)?;
        let table = self.lock();
        table.check_each(to, size, &expected.cached())?;
        table.copy_parts(to, size, |linear, to, offset, size| {
            linear
                .read_user(to, from + offset, size)
                .map_err(|_| svc::INVALID_CURRENT_MEMORY)
        })
    }

    /// Copies from this table to words of the kernel.
    #[doc(alias = "CopyMemoryFromLinearToKernel")]
    pub fn copy_to_kernel(
        &self,
        to: &[AtomicU32],
        from: ProcessAddress,
        expected: &Expected,
    ) -> Result<(), Error> {
        let size = size_of_val(to);
        self.expect_contains(from, size)?;
        let table = self.lock();
        table.check_each(from, size, &expected.cached())?;
        table.copy_parts(from, size, |linear, from, offset, size| {
            linear.read_words(from, to, offset..offset + size);
            Ok(())
        })
    }

    /// Copies from words of the kernel to this table.
    #[doc(alias = "CopyMemoryFromKernelToLinear")]
    pub fn copy_from_kernel(
        &self,
        to: ProcessAddress,
        from: &[AtomicU32],
        expected: &Expected,
    ) -> Result<(), Error> {
        let size = size_of_val(from);
        self.expect_contains(to, size)?;
        let table = self.lock();
        table.check_each(to, size, &expected.cached())?;
        table.copy_parts(to, size, |linear, to, offset, size| {
            linear.write_words(to, from, offset..offset + size);
            Ok(())
        })
    }

    /// Copies from this table to `receiver`, which can also be the same one. Without
    /// `expected_there`, the caller knows that the memory there is locked for it.
    #[doc(
        alias = "CopyMemoryFromHeapToHeap",
        alias = "CopyMemoryFromHeapToHeapWithoutCheckDestination"
    )]
    pub fn copy_to_table(
        &self,
        receiver: &Self,
        to: ProcessAddress,
        from: ProcessAddress,
        size: usize,
        expected_here: &Expected,
        expected_there: Option<&Expected>,
    ) -> Result<(), Error> {
        self.expect_contains(from, size)?;
        receiver.expect_contains(to, size)?;
        let tables = LockedPair::new(self, receiver);
        let (sender, receiver) = (&tables.first, tables.second());
        sender.check_each(from, size, &expected_here.cached())?;
        if let Some(expected) = expected_there {
            receiver.check_each(to, size, &expected.cached())?;
        }
        let mut from = sender.runs(from, size);
        let mut to = receiver.runs(to, size);
        let (mut source, mut target) = (from.next(), to.next());
        while let (Some(old), Some(new)) = (&mut source, &mut target) {
            let is_heap = |start: &PhysicalAddress| self.is_heap(*start);
            let from_start = old.start.filter(is_heap);
            let to_start = new.start.filter(is_heap);
            let from_start = from_start.ok_or(svc::INVALID_CURRENT_MEMORY)?;
            let to_start = to_start.ok_or(svc::INVALID_CURRENT_MEMORY)?;
            let size = old.size.min(new.size);
            self.memory.linear().copy(to_start, from_start, size);
            old.skip(size);
            new.skip(size);
            if old.size == 0 {
                source = from.next();
            }
            if new.size == 0 {
                target = to.next();
            }
        }
        Ok(())
    }
}
