// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Where everything is in memory.
//!
//! The kernel puts its [`Layout`] together while it starts, in this order.
//!
//! 1. The virtual regions of the kernel and its code, and
//!    [`Layout::add_devices`].
//! 2. A random place with [`Layout::place`] for each other region of the kernel,
//!    and [`Layout::place_mapped`] for the devices that it uses itself.
//! 3. [`Layout::add_memory`], and the parts of it that are for the kernel.
//! 4. [`Layout::add_linear_regions`] for the rest.
//! 5. [`Layout::add_pools`].

#![forbid(unsafe_code)]

mod board;
pub mod region;
#[cfg(test)]
mod tests;

use core::ops::{Range, RangeInclusive};

use ams_kern_core::address::{PAGE_SIZE, VirtualAddress};
use ams_kern_core::cpu::CoreId;
use ams_util::{GIB, KIB, MIB};

pub use board::{MAIN_MEMORY_SIZE, MAIN_MEMORY_SIZE_MAX, MAIN_MEMORY_START, PoolSizes};
use region::{Region, RegionTree, RegionType};

use crate::secure::APPLET_MEMORY_SIZE;

/// The alignment of regions with a random address.
#[doc(alias = "KernelAslrAlignment")]
pub const REGION_ALIGNMENT: usize = 2 * MIB;

/// The virtual addresses of the kernel. The last 2 MiB are not used, so no
/// address after a region is zero.
#[doc(
    alias = "KernelVirtualAddressSpaceBase",
    alias = "KernelVirtualAddressSpaceEnd"
)]
pub const VIRTUAL_SPACE: Range<u64> = 0xFFFF_FF80_0000_0000..0xFFFF_FFFF_FFE0_0000;

#[doc(
    alias = "KernelPhysicalAddressSpaceBase",
    alias = "KernelPhysicalAddressSpaceEnd"
)]
pub const PHYSICAL_SPACE: Range<u64> = 0..1 << 48;

/// Memory for the page tables of the largest possible memory.
#[doc(alias = "KernelPageTableHeapSize")]
pub const TABLE_HEAP_SIZE: usize =
    (MAIN_MEMORY_SIZE_MAX / GIB + MAIN_MEMORY_SIZE_MAX / (2 * MIB)) * PAGE_SIZE;
#[doc(alias = "KernelInitialPageHeapSize")]
pub const INITIAL_PAGE_HEAP_SIZE: usize = 128 * KIB;
#[doc(alias = "KernelSlabHeapDataSize")]
pub const SLAB_HEAP_DATA_SIZE: usize = 5 * MIB;
#[doc(alias = "KernelSlabHeapGapsSizeMax")]
pub const SLAB_HEAP_MAX_GAPS_SIZE: usize = 2 * MIB - 64 * KIB;
#[doc(alias = "KernelSlabHeapSize")]
pub const SLAB_HEAP_SIZE: usize = SLAB_HEAP_DATA_SIZE + SLAB_HEAP_MAX_GAPS_SIZE;
#[doc(alias = "KernelPageBufferHeapSize")]
pub const PAGE_BUFFER_HEAP_SIZE: usize = 0x3E_0000;
/// What is added to the slab heap for more threads.
#[doc(alias = "KernelSlabHeapAdditionalSize")]
pub const SLAB_HEAP_ADDITIONAL_SIZE: usize = 0x14_8000;
#[doc(alias = "KernelPageBufferAdditionalSize")]
pub const PAGE_BUFFER_ADDITIONAL_SIZE: usize = 0x33_C000;
#[doc(alias = "KernelResourceSize")]
pub const RESOURCE_SIZE: usize =
    TABLE_HEAP_SIZE + INITIAL_PAGE_HEAP_SIZE + SLAB_HEAP_SIZE + PAGE_BUFFER_HEAP_SIZE;

/// Returns the size of the memory for slabs, the applet memory and page tables,
/// which comes after the code of the kernel.
#[doc(alias = "GetResourceRegionSizeForInit")]
pub const fn resource_region_size(has_more_threads: bool) -> usize {
    let additional_size = if has_more_threads {
        SLAB_HEAP_ADDITIONAL_SIZE + PAGE_BUFFER_ADDITIONAL_SIZE
    } else {
        0
    };
    RESOURCE_SIZE + APPLET_MEMORY_SIZE + additional_size
}

/// The page table that the kernel has while it starts.
pub trait StartupTable {
    /// Returns a random number in a range.
    #[doc(alias = "GenerateRandomRange")]
    fn random(&mut self, range: RangeInclusive<u64>) -> u64;

    /// Returns whether nothing is mapped in a range.
    fn is_free(&self, address: u64, size: usize) -> bool;

    /// Maps the pages of a region, which can be a device or normal memory.
    fn map(&mut self, address: u64, physical: u64, size: usize, region_type: RegionType);
}

/// The largest number of regions in an address space.
#[doc(alias = "MaxMemoryRegions")]
pub const MAX_REGIONS: usize = 100;

/// The regions of both address spaces.
///
/// The pair of a region is where it is in the other one.
#[derive(Clone, Debug)]
#[doc(alias = "KMemoryLayout")]
pub struct Layout {
    #[doc(alias = "GetPhysicalMemoryRegionTree")]
    pub physical_regions: RegionTree<MAX_REGIONS>,
    #[doc(alias = "GetVirtualMemoryRegionTree")]
    pub virtual_regions: RegionTree<MAX_REGIONS>,
}

impl Default for Layout {
    fn default() -> Self {
        Self::new()
    }
}

impl Layout {
    pub const fn new() -> Self {
        Self {
            physical_regions: RegionTree::new(PHYSICAL_SPACE.start, PHYSICAL_SPACE.end - 1),
            virtual_regions: RegionTree::new(VIRTUAL_SPACE.start, VIRTUAL_SPACE.end - 1),
        }
    }

    /// Returns a random address for a new virtual region that is inside of regions
    /// with exactly the type `inside`, and keeps the distance `guard_size` to
    /// others.
    ///
    /// This does not end if there is no such place.
    ///
    /// # Panics
    ///
    /// Panics if there is no region with the type, or if the first one is not
    /// aligned.
    #[doc(
        alias = "GetRandomAlignedRegion",
        alias = "GetRandomAlignedRegionWithGuard"
    )]
    pub fn place(
        &self,
        table: &mut impl StartupTable,
        size: usize,
        alignment: usize,
        inside: RegionType,
        guard_size: usize,
    ) -> u64 {
        assert_ne!(size, 0);
        let extents = self.virtual_regions.extents(inside);
        let alignment = alignment as u64;
        assert!(extents.start.is_multiple_of(alignment));
        let indices = extents.start / alignment..=(extents.end - 1) / alignment;
        loop {
            let start = table.random(indices.clone()) * alignment;
            let Some(last) = start.checked_add((size + guard_size) as u64 - 1) else {
                continue;
            };
            let Some(before) = start.checked_sub(guard_size as u64) else {
                continue;
            };
            let is_inside = |region: &Region| last <= region.last && region.region_type == inside;
            if last < extents.end
                && table.is_free(start, size)
                && self.virtual_regions.find(before).is_some_and(is_inside)
            {
                return start;
            }
        }
    }

    /// Maps all physical regions derived from `base` that the kernel uses itself,
    /// at random places in the region for various things.
    ///
    /// The largest ones come first, because they need the most space.
    ///
    /// # Panics
    ///
    /// Panics if there are too many regions.
    pub fn place_mapped(
        &mut self,
        table: &mut impl StartupTable,
        base: RegionType,
        virtual_type: RegionType,
    ) {
        let base = base | RegionType::SHOULD_KERNEL_MAP;
        loop {
            let largest = self
                .physical_regions
                .derived_from(base)
                .filter(|it| !it.region_type.is_derived_from(RegionType::DID_KERNEL_MAP))
                .reduce(|first, second| {
                    if first.size() < second.size() {
                        second
                    } else {
                        first
                    }
                });
            let Some(&region) = largest else {
                return;
            };
            let (physical, size, alignment) = pages_of(&region);
            let misc = RegionType::KERNEL_MISC;
            let address = self.place(table, size, alignment, misc, PAGE_SIZE);
            self.virtual_regions
                .insert(address, size, virtual_type, 0, 0)
                .expect("the place is free");
            self.physical_regions
                .add_to_type(region.start, RegionType::DID_KERNEL_MAP);
            self.physical_regions
                .set_pair(region.start, address + (region.start - physical));
            table.map(address, physical, size, region.region_type);
        }
    }

    /// Returns how much space the regions for [`Layout::place_mapped`] need at
    /// most, without space between them.
    pub fn mapped_size(&self) -> usize {
        self.physical_regions
            .derived_from(RegionType::SHOULD_KERNEL_MAP)
            .map(|region| {
                let (_, size, alignment) = pages_of(region);
                size + alignment
            })
            .sum()
    }

    /// Gives all physical memory without another use so far to the linear map, and
    /// all memory of the linear map a virtual region.
    ///
    /// Returns the distance between the physical and the virtual address of that
    /// memory.
    ///
    /// # Panics
    ///
    /// Panics if there is no memory or if there are too many regions.
    pub fn add_linear_regions(&mut self, table: &mut impl StartupTable) -> u64 {
        const ALIGNMENT: usize = GIB;
        let linear = RegionType::LINEAR_MAPPED;
        self.physical_regions
            .replace_type(RegionType::DRAM, RegionType::DRAM | linear);
        let extents = self.physical_regions.extents(linear);
        let physical = extents.start / ALIGNMENT as u64 * ALIGNMENT as u64;
        let size = extents.end.next_multiple_of(ALIGNMENT as u64) - physical;
        let none = RegionType::NONE;
        let address = self.place(table, size as usize, ALIGNMENT, none, ALIGNMENT);
        let distance = address - physical;

        let mut mapped: Option<Range<u64>> = None;
        let mut map = |part: Range<u64>| {
            let size = (part.end - part.start) as usize;
            let region_type = RegionType::DRAM | linear;
            table.map(part.start + distance, part.start, size, region_type);
        };
        for region in self.physical_regions.iter_mut() {
            if !region.region_type.is_derived_from(linear) {
                continue;
            }
            // Neighbors are mapped together, because then they can have larger blocks.
            match &mut mapped {
                Some(part) if part.end == region.start => part.end = region.end(),
                _ => {
                    if let Some(part) = mapped.replace(region.range()) {
                        map(part);
                    }
                }
            }
            let address = region.start + distance;
            if !region
                .region_type
                .is_derived_from(RegionType::SHOULD_KERNEL_MAP)
            {
                region.pair = Some(address);
            }
            let virtual_type = region.region_type.for_linear_mapping();
            self.virtual_regions
                .insert(address, region.size(), virtual_type, 0, 0)
                .expect("the place is free");
            self.virtual_regions.set_pair(address, region.start);
        }
        if let Some(part) = mapped {
            map(part);
        }
        distance
    }

    /// Returns the end of a stack that a core has from the start.
    ///
    /// # Panics
    ///
    /// Panics if there is no such stack.
    #[doc(
        alias = "GetMainStackTopAddress",
        alias = "GetIdleStackTopAddress",
        alias = "GetExceptionStackTopAddress"
    )]
    pub fn stack_top(&self, core: CoreId, stack: RegionType) -> VirtualAddress {
        let region = self
            .virtual_regions
            .find_type_with(stack, core.index() as u32)
            .expect("each core has its stacks");
        VirtualAddress::new(region.end())
    }

    /// Returns where the kernel has mapped a device.
    ///
    /// # Panics
    ///
    /// Panics if it did not.
    #[doc(alias = "GetDeviceVirtualAddress")]
    pub fn device_address(&self, device: RegionType) -> VirtualAddress {
        let region = self.physical_regions.derived_from(device).next();
        let address = region.and_then(|region| region.pair);
        VirtualAddress::new(address.expect("the kernel uses the device"))
    }

    /// Returns the sizes of the whole memory and of the part for the kernel.
    #[doc(alias = "GetTotalAndKernelMemorySizes")]
    pub fn memory_sizes(&self) -> (usize, usize) {
        let mut total_size = 0;
        let mut kernel_size = 0;
        for region in self.physical_regions.derived_from(RegionType::DRAM) {
            total_size += region.size();
            if !region
                .region_type
                .is_derived_from(RegionType::DRAM_USER_POOL)
            {
                kernel_size += region.size();
            }
        }
        (total_size, kernel_size)
    }
}

/// Returns the first address, the size and the best alignment for the pages of a
/// region.
fn pages_of(region: &Region) -> (u64, usize, usize) {
    let start = region.start / PAGE_SIZE as u64 * PAGE_SIZE as u64;
    let size = region.end().next_multiple_of(PAGE_SIZE as u64) - start;
    let is_large = (start | size).is_multiple_of(REGION_ALIGNMENT as u64);
    let alignment = if is_large {
        REGION_ALIGNMENT
    } else {
        PAGE_SIZE
    };
    (start, size as usize, alignment)
}
