// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Addresses that get their memory later.

use core::ops::Range;
use core::ptr::{NonNull, slice_from_raw_parts_mut, with_exposed_provenance_mut};
use core::sync::atomic::{AtomicBool, Ordering::SeqCst};

use ams_results::{Error, Result, os, svc};
use ams_svc::{Handle, InfoType};
use ams_svc_user::{info, map_physical_memory, unmap_physical_memory};

use super::{check_size, convert};
use crate::sync::Mutex;
use crate::{MEMORY_PAGE_SIZE, expect_success};

/// The alias region of the process, for programs whose metadata gives them a system resource.
///
/// It gives out ranges of addresses, and puts memory there when it is needed. `REGIONS` is the
/// number of ranges that can exist at a time. Each of them takes 16 bytes of the value, and nothing
/// else is allocated.
///
/// Addresses and memory are valid until they are freed, or until the value is dropped.
#[doc(alias = "VammManager")]
#[derive(Debug)]
pub struct VirtualAddressMemory<const REGIONS: usize> {
    regions: Mutex<Regions<REGIONS>>,
}

/// How much memory the kernel uses for its own tables.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "VirtualAddressMemoryResourceUsage")]
pub struct VirtualAddressMemoryUsage {
    pub assigned_size: u64,
    pub used_size: u64,
}

/// There is only one alias region, so there can only be one value.
static IS_TAKEN: AtomicBool = AtomicBool::new(false);

fn process_info(kind: InfoType) -> Result<u64> {
    info(kind, Handle::CURRENT_PROCESS, 0)
}

fn assigned_size() -> u64 {
    process_info(InfoType::SYSTEM_RESOURCE_SIZE_TOTAL).unwrap_or(0)
}

const MAP_ERRORS: &[(Error, Error)] = &[
    (svc::OUT_OF_RESOURCE, os::OUT_OF_RESOURCE),
    (svc::OUT_OF_MEMORY, os::OUT_OF_MEMORY),
    (svc::LIMIT_REACHED, os::OUT_OF_MEMORY),
];

const UNMAP_ERRORS: &[(Error, Error)] = &[
    (svc::INVALID_CURRENT_MEMORY, os::BUSY),
    (svc::OUT_OF_RESOURCE, os::OUT_OF_RESOURCE),
    (svc::OUT_OF_MEMORY, os::OUT_OF_MEMORY),
    (svc::LIMIT_REACHED, os::OUT_OF_MEMORY),
];

impl<const REGIONS: usize> VirtualAddressMemory<REGIONS> {
    /// Returns the alias region, or nothing if the process has no system resource or if another
    /// value exists already.
    #[doc(alias = "InitializeVirtualAddressMemory")]
    pub fn take() -> Option<Self> {
        if !Self::is_enabled() || IS_TAKEN.swap(true, SeqCst) {
            return None;
        }
        let get = |kind| expect_success(process_info(kind)) as usize;
        let start = get(InfoType::ALIAS_REGION_ADDRESS);
        let size = get(InfoType::ALIAS_REGION_SIZE) - get(InfoType::ALIAS_REGION_EXTRA_SIZE);
        Some(Self {
            regions: Mutex::new(Regions::new(start..start + size)),
        })
    }

    /// Returns whether the process has a system resource.
    #[doc(alias = "IsVirtualAddressMemoryEnabled")]
    pub fn is_enabled() -> bool {
        assigned_size() > 0
    }

    #[doc(alias = "GetVirtualAddressMemoryResourceUsage")]
    pub fn usage(&self) -> VirtualAddressMemoryUsage {
        /// What the kernel may need on top.
        const RESERVE: u64 = 0x8_0000;
        let assigned_size = assigned_size();
        let used_size = process_info(InfoType::SYSTEM_RESOURCE_SIZE_USED).unwrap_or(0);
        VirtualAddressMemoryUsage {
            assigned_size,
            used_size: assigned_size.min(used_size + RESERVE),
        }
    }

    /// Reserves addresses without memory.
    ///
    /// # Panics
    ///
    /// Panics if the size is zero or not a multiple of a page.
    #[doc(alias = "AllocateAddressRegion")]
    pub fn reserve(&self, size: usize) -> Result<NonNull<[u8]>> {
        check_size(size);
        Ok(pointer(self.regions.lock().allocate(size)?, size))
    }

    /// Reserves addresses and puts memory there.
    ///
    /// # Panics
    ///
    /// Panics if the size is zero or not a multiple of a page.
    #[doc(alias = "AllocateMemory")]
    pub fn allocate(&self, size: usize) -> Result<NonNull<[u8]>> {
        check_size(size);
        let mut regions = self.regions.lock();
        let address = regions.allocate(size)?;
        map(address, size).inspect_err(|_| {
            regions.remove(address);
        })?;
        Ok(pointer(address, size))
    }

    /// Puts memory at reserved addresses. Pages that have memory already keep it.
    ///
    /// # Panics
    ///
    /// Panics if the range is not made of whole pages.
    #[doc(alias = "AllocateMemoryPages")]
    pub fn allocate_pages(&self, pages: *mut [u8]) -> Result {
        let (address, size) = check_pages(pages);
        let regions = self.regions.lock();
        match regions.contains(address, size) {
            true => map(address, size),
            false => Err(os::INVALID_PARAMETER),
        }
    }

    /// Takes the memory at reserved addresses away.
    ///
    /// # Panics
    ///
    /// Panics if the range is not made of whole pages.
    ///
    /// # Safety
    ///
    /// Nothing may access the pages any more.
    #[doc(alias = "FreeMemoryPages")]
    pub unsafe fn free_pages(&self, pages: *mut [u8]) -> Result {
        let (address, size) = check_pages(pages);
        let regions = self.regions.lock();
        match regions.contains(address, size) {
            true => unmap(address, size),
            false => Err(os::INVALID_PARAMETER),
        }
    }

    /// Frees reserved addresses, which must be the start of a region, and the memory there.
    ///
    /// # Safety
    ///
    /// Nothing may access the region any more.
    #[doc(alias = "FreeAddressRegion")]
    pub unsafe fn free(&self, start: *mut u8) -> Result {
        let mut regions = self.regions.lock();
        let address = start.addr();
        let size = regions.size(address).ok_or(os::INVALID_PARAMETER)?;
        unmap(address, size)?;
        regions.remove(address);
        Ok(())
    }
}

impl<const REGIONS: usize> Drop for VirtualAddressMemory<REGIONS> {
    fn drop(&mut self) {
        for region in self.regions.get_mut().used() {
            expect_success(unmap(region.start, region.len()));
        }
        IS_TAKEN.store(false, SeqCst);
    }
}

fn pointer(address: usize, size: usize) -> NonNull<[u8]> {
    let memory = slice_from_raw_parts_mut(with_exposed_provenance_mut(address), size);
    NonNull::new(memory).expect("the kernel never uses the address zero")
}

#[track_caller]
fn check_pages(pages: *mut [u8]) -> (usize, usize) {
    let (address, size) = (pages.addr(), pages.len());
    check_size(size);
    assert!(address.is_multiple_of(MEMORY_PAGE_SIZE));
    (address, size)
}

/// Puts memory in a region that the caller has reserved.
fn map(address: usize, size: usize) -> Result {
    // SAFETY: The region is reserved, and memory that is there already stays.
    let result = unsafe { map_physical_memory(with_exposed_provenance_mut(address), size) };
    convert(result, MAP_ERRORS)
}

/// Removes the memory from a region that nobody uses any more.
fn unmap(address: usize, size: usize) -> Result {
    // SAFETY: All pointers to the region end here, which their users have to know.
    let result = unsafe { unmap_physical_memory(with_exposed_provenance_mut(address), size) };
    convert(result, UNMAP_ERRORS)
}

/// The reserved parts of an address space, sorted by address.
#[derive(Debug)]
#[doc(alias = "AddressRegionManager")]
struct Regions<const N: usize> {
    space: Range<usize>,
    regions: [Range<usize>; N],
    count: usize,
}

impl<const N: usize> Regions<N> {
    fn new(space: Range<usize>) -> Self {
        Self {
            space,
            regions: [const { 0..0 }; N],
            count: 0,
        }
    }

    fn used(&self) -> &[Range<usize>] {
        &self.regions[..self.count]
    }

    /// Reserves addresses in the last gap that is large enough, with a free page on both sides.
    fn allocate(&mut self, size: usize) -> Result<usize> {
        if self.count == N {
            return Err(os::OUT_OF_MEMORY);
        }
        let align = select_alignment(size);
        let (index, start) = (0..=self.count)
            .rev()
            .find_map(|index| {
                let before = index.checked_sub(1).map(|before| self.regions[before].end);
                let after = self.used().get(index).map(|after| after.start);
                let start = before.unwrap_or(self.space.start) + MEMORY_PAGE_SIZE;
                let start = start.checked_next_multiple_of(align)?;
                let end = start.checked_add(size)?.checked_add(MEMORY_PAGE_SIZE)?;
                (end <= after.unwrap_or(self.space.end)).then_some((index, start))
            })
            .ok_or(os::OUT_OF_VIRTUAL_ADDRESS_SPACE)?;
        self.regions[self.count] = start..start + size;
        self.count += 1;
        self.regions[index..self.count].rotate_right(1);
        Ok(start)
    }

    fn remove(&mut self, address: usize) {
        if let Some(index) = self
            .used()
            .iter()
            .position(|region| region.start == address)
        {
            self.regions[index..self.count].rotate_left(1);
            self.count -= 1;
        }
    }

    /// Returns the size of the region that starts at an address.
    fn size(&self, address: usize) -> Option<usize> {
        let mut regions = self.used().iter();
        let region = regions.find(|region| region.start == address)?;
        Some(region.len())
    }

    #[doc(alias = "IsAlreadyAllocated")]
    fn contains(&self, address: usize, size: usize) -> bool {
        let is_inside =
            |region: &Range<usize>| region.contains(&address) && size <= region.end - address;
        self.used().iter().any(is_inside)
    }
}

/// Returns an alignment that lets the kernel use large pages.
const fn select_alignment(size: usize) -> usize {
    const MIB: usize = 0x10_0000;
    const GIB: usize = 1024 * MIB;
    match size {
        ..0x20_0000 => 0x1_0000,
        0x20_0000..0x40_0000 => 2 * MIB,
        0x40_0000..0x200_0000 => 4 * MIB,
        0x200_0000..GIB => 32 * MIB,
        _ => GIB,
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use ams_util::TinyMt;
    use std::vec::Vec;

    const PAGE: usize = MEMORY_PAGE_SIZE;

    #[test]
    fn regions_keep_their_distance() {
        let space = 0x1234_5000..0x1234_5000 + 0x1000_0000;
        let mut regions = Regions::<24>::new(space.clone());
        let mut known: Vec<Range<usize>> = Vec::new();
        let mut generator = TinyMt::from_seed(3);
        let mut failures = 0;
        for _ in 0..5000 {
            let random = generator.next_u64() as usize;
            if random % 5 < 2 && !known.is_empty() {
                let region = known.swap_remove(random / 5 % known.len());
                assert_eq!(regions.size(region.start), Some(region.len()));
                assert!(regions.contains(region.end - PAGE, PAGE));
                assert!(!regions.contains(region.end - PAGE, 2 * PAGE));
                regions.remove(region.start);
                assert_eq!(regions.size(region.start), None);
                continue;
            }
            let size = (random / 5 % 0x3000 + 1) * PAGE;
            match regions.allocate(size) {
                Ok(start) => {
                    let end = start + size;
                    assert_eq!(start % select_alignment(size), 0);
                    assert!(space.start < start && end < space.end);
                    assert!(
                        known
                            .iter()
                            .all(|other| other.end < start || end < other.start)
                    );
                    known.push(start..end);
                }
                Err(error) => {
                    let is_full = known.len() == 24;
                    let expected = match is_full {
                        true => os::OUT_OF_MEMORY,
                        false => os::OUT_OF_VIRTUAL_ADDRESS_SPACE,
                    };
                    assert_eq!(error, expected);
                    failures += 1;
                }
            }
            assert!(regions.used().is_sorted_by_key(|region| region.start));
            assert_eq!(regions.used().len(), known.len());
        }
        assert!(failures > 0);
    }

    #[test]
    fn fills_gaps_from_the_end() {
        let mut regions = Regions::<4>::new(0..0x10_0000);
        let first = regions.allocate(PAGE).unwrap();
        let second = regions.allocate(PAGE).unwrap();
        let third = regions.allocate(PAGE).unwrap();
        assert_eq!([first, second, third], [0x1_0000, 0x2_0000, 0x3_0000]);
        regions.remove(second);
        assert_eq!(regions.allocate(PAGE), Ok(0x4_0000));
        // Only the gap between the first two is left when nothing fits behind the last one.
        regions.remove(0x4_0000);
        assert_eq!(regions.allocate(0xB_0000), Ok(0x4_0000));
        assert_eq!(regions.allocate(PAGE), Ok(0x2_0000));
    }
}
