// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use crate::PhysicalAddress;

/// Finds out where device registers are mapped.
pub trait IoMapping {
    /// Returns the virtual address for `size` bytes at `address`, or `None` if
    /// they are not mapped.
    #[doc(alias = "QueryIoMapping")]
    fn query(&self, address: PhysicalAddress, size: usize) -> Option<usize>;
}

impl<M: IoMapping + ?Sized> IoMapping for &M {
    fn query(&self, address: PhysicalAddress, size: usize) -> Option<usize> {
        (**self).query(address, size)
    }
}

/// Registers are at their physical address, as on the boot processor.
#[derive(Clone, Copy, Debug, Default)]
pub struct IdentityMapping;

impl IoMapping for IdentityMapping {
    fn query(&self, address: PhysicalAddress, _: usize) -> Option<usize> {
        usize::try_from(address).ok()
    }
}

/// A range of registers with a fixed mapping.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IoRegion {
    pub physical: PhysicalAddress,
    pub virtual_address: usize,
    pub size: usize,
}

impl IoRegion {
    fn translate(&self, address: PhysicalAddress, size: usize) -> Option<usize> {
        let offset = usize::try_from(address.checked_sub(self.physical)?).ok()?;
        (offset < self.size && size <= self.size - offset).then(|| self.virtual_address + offset)
    }
}

/// Registers are in a list of regions, as in the secure monitor. Addresses
/// outside of all regions are mapped to themselves.
#[derive(Clone, Copy, Debug)]
pub struct RegionMapping<'a>(pub &'a [IoRegion]);

impl IoMapping for RegionMapping<'_> {
    fn query(&self, address: PhysicalAddress, size: usize) -> Option<usize> {
        self.0
            .iter()
            .find_map(|region| region.translate(address, size))
            .or_else(|| IdentityMapping.query(address, size))
    }
}
