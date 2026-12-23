// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Regions of the physical and of the virtual address space of the kernel.

#![forbid(unsafe_code)]

use core::fmt;
use core::ops::{BitOr, Range};

/// What a region is for.
///
/// A type has the bits of the more general types that it is derived from. The
/// upper bits are attributes. The numbers are the ones of the original kernel.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
#[doc(alias = "KMemoryRegionType")]
pub struct RegionType(u32);

macro_rules! region_types {
    ($($name:ident = $value:expr, $alias:literal;)*) => {
        impl RegionType {
            $(
                #[doc(alias = $alias)]
                pub const $name: Self = Self($value);
            )*
        }

        const NAMES: &[(RegionType, &str)] = &[$((RegionType::$name, stringify!($name)),)*];
    };
}

const PROTECTED: u32 = 0x0200_0000;
const NO_USER_MAP: u32 = 0x4000_0000;
const LINEAR: u32 = 0x8000_0000;

region_types! {
    CARVEOUT_PROTECTED = PROTECTED, "KMemoryRegionAttr_CarveoutProtected";
    UNCACHED = 0x0400_0000, "KMemoryRegionAttr_Uncached";
    DID_KERNEL_MAP = 0x0800_0000, "KMemoryRegionAttr_DidKernelMap";
    SHOULD_KERNEL_MAP = 0x1000_0000, "KMemoryRegionAttr_ShouldKernelMap";
    USER_READ_ONLY = 0x2000_0000, "KMemoryRegionAttr_UserReadOnly";
    NO_USER_MAP = NO_USER_MAP, "KMemoryRegionAttr_NoUserMap";
    LINEAR_MAPPED = LINEAR, "KMemoryRegionAttr_LinearMapped";

    NONE = 0, "KMemoryRegionType_None";
    KERNEL = 0x1, "KMemoryRegionType_Kernel";
    DRAM = 0x2, "KMemoryRegionType_Dram";

    DRAM_KERNEL_BASE = 0xE | PROTECTED | NO_USER_MAP, "KMemoryRegionType_DramKernelBase";
    DRAM_RESERVED_BASE = 0x16, "KMemoryRegionType_DramReservedBase";
    DRAM_HEAP_BASE = 0x26 | LINEAR, "KMemoryRegionType_DramHeapBase";
    DRAM_KERNEL_CODE = 0xCE | PROTECTED | NO_USER_MAP, "KMemoryRegionType_DramKernelCode";
    DRAM_KERNEL_SLAB = 0x14E | PROTECTED | NO_USER_MAP, "KMemoryRegionType_DramKernelSlab";
    DRAM_KERNEL_TABLE_HEAP = 0x24E | PROTECTED | NO_USER_MAP | LINEAR,
        "KMemoryRegionType_DramKernelPtHeap";
    DRAM_KERNEL_INITIAL_TABLES = 0x44E | PROTECTED | NO_USER_MAP | LINEAR,
        "KMemoryRegionType_DramKernelInitPt";
    DRAM_KERNEL_SECURE_APPLET_MEMORY = 0x18E | PROTECTED | NO_USER_MAP | LINEAR,
        "KMemoryRegionType_DramKernelSecureAppletMemory";
    DRAM_KERNEL_SECURE_UNKNOWN = 0x28E | PROTECTED | NO_USER_MAP | LINEAR,
        "KMemoryRegionType_DramKernelSecureUnknown";
    DRAM_RESERVED_EARLY = 0x16 | NO_USER_MAP, "KMemoryRegionType_DramReservedEarly";
    KERNEL_TRACE_BUFFER = 0xD6 | LINEAR | 0x2000_0000, "KMemoryRegionType_KernelTraceBuffer";
    ON_MEMORY_BOOT_IMAGE = 0x156, "KMemoryRegionType_OnMemoryBootImage";
    DEVICE_TREE = 0x256, "KMemoryRegionType_DTB";
    DRAM_POOL_PARTITION = 0x26 | LINEAR | NO_USER_MAP, "KMemoryRegionType_DramPoolPartition";
    DRAM_POOL_MANAGEMENT = 0xE6 | LINEAR | NO_USER_MAP | PROTECTED,
        "KMemoryRegionType_DramPoolManagement";
    DRAM_USER_POOL = 0x266 | LINEAR | NO_USER_MAP, "KMemoryRegionType_DramUserPool";
    DRAM_APPLICATION_POOL = 0xE66 | LINEAR | NO_USER_MAP, "KMemoryRegionType_DramApplicationPool";
    DRAM_APPLET_POOL = 0x1666 | LINEAR | NO_USER_MAP, "KMemoryRegionType_DramAppletPool";
    DRAM_SYSTEM_NON_SECURE_POOL = 0x1A66 | LINEAR | NO_USER_MAP,
        "KMemoryRegionType_DramSystemNonSecurePool";
    DRAM_SYSTEM_POOL = 0x2666 | LINEAR | NO_USER_MAP | PROTECTED,
        "KMemoryRegionType_DramSystemPool";

    VIRTUAL_DRAM_HEAP_BASE = 0x1A, "KMemoryRegionType_VirtualDramHeapBase";
    VIRTUAL_DRAM_KERNEL_TABLE_HEAP = 0x2A, "KMemoryRegionType_VirtualDramKernelPtHeap";
    VIRTUAL_DRAM_KERNEL_TRACE_BUFFER = 0x4A, "KMemoryRegionType_VirtualDramKernelTraceBuffer";
    VIRTUAL_DRAM_UNKNOWN_DEBUG = 0x32, "KMemoryRegionType_VirtualDramUnknownDebug";
    VIRTUAL_DRAM_KERNEL_SECURE_APPLET_MEMORY = 0x52,
        "KMemoryRegionType_VirtualDramKernelSecureAppletMemory";
    VIRTUAL_DRAM_KERNEL_SECURE_UNKNOWN = 0x92, "KMemoryRegionType_VirtualDramKernelSecureUnknown";
    VIRTUAL_DRAM_KERNEL_INITIAL_TABLES = 0x31A, "KMemoryRegionType_VirtualDramKernelInitPt";
    VIRTUAL_DRAM_POOL_MANAGEMENT = 0x51A, "KMemoryRegionType_VirtualDramPoolManagement";
    VIRTUAL_DRAM_USER_POOL = 0x61A, "KMemoryRegionType_VirtualDramUserPool";
    VIRTUAL_DRAM_APPLICATION_POOL = 0x361A, "KMemoryRegionType_VirtualDramApplicationPool";
    VIRTUAL_DRAM_APPLET_POOL = 0x561A, "KMemoryRegionType_VirtualDramAppletPool";
    VIRTUAL_DRAM_SYSTEM_NON_SECURE_POOL = 0x661A,
        "KMemoryRegionType_VirtualDramSystemNonSecurePool";
    VIRTUAL_DRAM_SYSTEM_POOL = 0x961A, "KMemoryRegionType_VirtualDramSystemPool";

    DEVICE_BASE = 0x5, "KMemoryRegionType_ArchDeviceBase";
    UART = 0x1D, "KMemoryRegionType_Uart";
    INTERRUPT_CPU_INTERFACE = 0x2D | NO_USER_MAP, "KMemoryRegionType_InterruptCpuInterface";
    INTERRUPT_DISTRIBUTOR = 0x4D | NO_USER_MAP, "KMemoryRegionType_InterruptDistributor";
    MEMORY_CONTROLLER = 0x55 | NO_USER_MAP, "KMemoryRegionType_MemoryController";
    MEMORY_CONTROLLER_1 = 0x65 | NO_USER_MAP, "KMemoryRegionType_MemoryController1";
    MEMORY_CONTROLLER_0 = 0x95 | NO_USER_MAP, "KMemoryRegionType_MemoryController0";
    POWER_MANAGEMENT_CONTROLLER = 0x1A5, "KMemoryRegionType_PowerManagementController";
    LEGACY_LPS_DEVICES = 0xC5, "KMemoryRegionType_LegacyLpsDevices";
    LEGACY_LPS_EXCEPTION_VECTORS = 0x3C5, "KMemoryRegionType_LegacyLpsExceptionVectors";
    LEGACY_LPS_IRAM = 0x5C5, "KMemoryRegionType_LegacyLpsIram";
    LEGACY_LPS_FLOW_CONTROLLER = 0x6C5, "KMemoryRegionType_LegacyLpsFlowController";
    LEGACY_LPS_PRIMARY_INTERRUPTS = 0x9C5, "KMemoryRegionType_LegacyLpsPrimaryICtlr";
    LEGACY_LPS_SEMAPHORE = 0xAC5, "KMemoryRegionType_LegacyLpsSemaphore";
    LEGACY_LPS_ATOMICS = 0xCC5, "KMemoryRegionType_LegacyLpsAtomics";
    LEGACY_LPS_CLOCK_AND_RESET = 0x11C5, "KMemoryRegionType_LegacyLpsClkRst";

    KERNEL_CODE = 0x19, "KMemoryRegionType_KernelCode";
    KERNEL_STACK = 0x29, "KMemoryRegionType_KernelStack";
    KERNEL_MISC = 0x49, "KMemoryRegionType_KernelMisc";
    KERNEL_SLAB = 0x89, "KMemoryRegionType_KernelSlab";
    KERNEL_MISC_DERIVED_BASE = 0x149, "KMemoryRegionType_KernelMiscDerivedBase";
    KERNEL_MISC_MAIN_STACK = 0xB49, "KMemoryRegionType_KernelMiscMainStack";
    KERNEL_MISC_MAPPED_DEVICE = 0xD49, "KMemoryRegionType_KernelMiscMappedDevice";
    KERNEL_MISC_EXCEPTION_STACK = 0x1349, "KMemoryRegionType_KernelMiscExceptionStack";
    KERNEL_MISC_UNKNOWN_DEBUG = 0x1549, "KMemoryRegionType_KernelMiscUnknownDebug";
    KERNEL_MISC_IDLE_STACK = 0x2349, "KMemoryRegionType_KernelMiscIdleStack";
    KERNEL_TEMP = 0x31, "KMemoryRegionType_KernelTemp";
}

impl RegionType {
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// Returns whether this is `base` or a special case of it.
    #[doc(alias = "IsDerivedFrom", alias = "HasTypeAttribute")]
    pub const fn is_derived_from(self, base: Self) -> bool {
        self.0 | base.0 == self.0
    }

    /// Returns the type of the virtual region for a physical region.
    #[doc(alias = "GetTypeForVirtualLinearMapping")]
    pub const fn for_linear_mapping(self) -> Self {
        if self.is_derived_from(Self::DRAM_KERNEL_TABLE_HEAP) {
            Self::VIRTUAL_DRAM_KERNEL_TABLE_HEAP
        } else if self.is_derived_from(Self::DRAM_KERNEL_SECURE_APPLET_MEMORY) {
            Self::VIRTUAL_DRAM_KERNEL_SECURE_APPLET_MEMORY
        } else if self.is_derived_from(Self::DRAM_KERNEL_SECURE_UNKNOWN) {
            Self::VIRTUAL_DRAM_KERNEL_SECURE_UNKNOWN
        } else if self.is_derived_from(Self::KERNEL_TRACE_BUFFER) {
            Self::VIRTUAL_DRAM_KERNEL_TRACE_BUFFER
        } else if self.is_derived_from(Self::SHOULD_KERNEL_MAP) {
            Self::VIRTUAL_DRAM_UNKNOWN_DEBUG
        } else {
            Self::DRAM
        }
    }
}

impl BitOr for RegionType {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl fmt::Debug for RegionType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let known = NAMES
            .iter()
            .filter(|(known, _)| self.is_derived_from(*known))
            .max_by_key(|(known, _)| known.0.count_ones());
        match known {
            Some((known, name)) if known == self => f.write_str(name),
            Some((known, name)) => write!(f, "{name} | {:#x}", self.0 & !known.0),
            None => write!(f, "{:#x}", self.0),
        }
    }
}

/// A part of an address space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "KMemoryRegion")]
pub struct Region {
    pub start: u64,
    /// The last address, because the end does not fit for the last region.
    pub last: u64,
    pub region_type: RegionType,
    /// A number that is up to the type, for example the core of a stack.
    pub attributes: u32,
    /// The address of the same memory in the other address space.
    pub pair: Option<u64>,
}

impl Region {
    /// # Panics
    ///
    /// Panics if the region is the whole address space.
    pub const fn size(&self) -> usize {
        (self.last - self.start + 1) as usize
    }

    /// Returns the end, which is not a part of the region.
    ///
    /// # Panics
    ///
    /// Panics for the last region of the address space.
    pub const fn end(&self) -> u64 {
        self.last.checked_add(1).expect("the region has an end")
    }

    pub const fn range(&self) -> Range<u64> {
        self.start..self.end()
    }

    pub const fn contains(&self, address: u64) -> bool {
        self.start <= address && address <= self.last
    }
}

/// The regions of an address space, sorted by address.
///
/// It starts as one region, and [`RegionTree::insert`] gives parts of it a more
/// special type.
#[derive(Clone, Debug)]
#[doc(alias = "KMemoryRegionTree")]
pub struct RegionTree<const N: usize> {
    regions: [Region; N],
    count: usize,
}

/// A region could not be inserted, because there is another one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Conflict;

const UNUSED: Region = Region {
    start: 0,
    last: 0,
    region_type: RegionType::NONE,
    attributes: 0,
    pair: None,
};

impl<const N: usize> RegionTree<N> {
    #[doc(alias = "InsertDirectly")]
    pub const fn new(start: u64, last: u64) -> Self {
        let mut regions = [UNUSED; N];
        regions[0] = Region {
            start,
            last,
            ..UNUSED
        };
        Self { regions, count: 1 }
    }

    pub fn regions(&self) -> &[Region] {
        &self.regions[..self.count]
    }

    pub fn iter(&self) -> core::slice::Iter<'_, Region> {
        self.regions().iter()
    }

    /// Returns the regions to change their pairs.
    pub(super) fn iter_mut(&mut self) -> core::slice::IterMut<'_, Region> {
        self.regions[..self.count].iter_mut()
    }

    /// Changes the type of all regions that have exactly the type `old`.
    #[doc(alias = "SetType")]
    pub fn replace_type(&mut self, old: RegionType, new: RegionType) {
        for region in self.iter_mut().filter(|region| region.region_type == old) {
            region.region_type = new;
        }
    }

    fn position(&self, address: u64) -> Option<usize> {
        let after = self.regions().partition_point(|it| it.start <= address);
        let index = after.checked_sub(1)?;
        self.regions[index].contains(address).then_some(index)
    }

    pub fn find(&self, address: u64) -> Option<&Region> {
        self.position(address).map(|index| &self.regions[index])
    }

    /// Returns the region that has exactly this type.
    #[doc(alias = "FindByType")]
    pub fn find_type(&self, region_type: RegionType) -> Option<&Region> {
        self.iter().find(|region| region.region_type == region_type)
    }

    #[doc(alias = "FindByTypeAndAttribute")]
    pub fn find_type_with(&self, region_type: RegionType, attributes: u32) -> Option<&Region> {
        self.iter()
            .find(|it| it.region_type == region_type && it.attributes == attributes)
    }

    /// Returns all regions with a type that is derived from `base`.
    #[doc(alias = "FindFirstDerived", alias = "FindLastDerived")]
    pub fn derived_from(&self, base: RegionType) -> impl DoubleEndedIterator<Item = &Region> {
        self.iter()
            .filter(move |region| region.region_type.is_derived_from(base))
    }

    /// Returns everything from the first to the last region that is derived from
    /// `base`.
    ///
    /// # Panics
    ///
    /// Panics if there is none.
    #[doc(alias = "GetDerivedRegionExtents")]
    pub fn extents(&self, base: RegionType) -> Range<u64> {
        let mut regions = self.derived_from(base);
        let Some(first) = regions.next() else {
            panic!("there is no region with the type {base:?}");
        };
        first.start..regions.next_back().unwrap_or(first).end()
    }

    /// Returns all regions that a range has a part of, or `None` if it is empty or
    /// not completely in the address space.
    pub fn parts(&self, address: u64, size: usize) -> Option<&[Region]> {
        let last = address.checked_add((size as u64).checked_sub(1)?)?;
        Some(&self.regions()[self.position(address)?..=self.position(last)?])
    }

    /// Returns whether `size` bytes at `address` are in regions that are derived
    /// from `base`.
    #[doc(alias = "IsTypedAddress")]
    pub fn is_derived_range(&self, address: u64, size: usize, base: RegionType) -> bool {
        self.parts(address, size).is_some_and(|parts| {
            parts
                .iter()
                .all(|region| region.region_type.is_derived_from(base))
        })
    }

    /// Gives a part of a region another type.
    ///
    /// # Panics
    ///
    /// Panics if there are too many regions, or if no region is there.
    pub fn insert(
        &mut self,
        start: u64,
        size: usize,
        region_type: RegionType,
        new_attributes: u32,
        old_attributes: u32,
    ) -> Result<(), Conflict> {
        let index = self.position(start).expect("the address is in a region");
        let old = self.regions[index];
        let last = start + (size as u64 - 1);
        if old.attributes != old_attributes
            || old.last < last
            || !region_type.is_derived_from(old.region_type)
        {
            return Err(Conflict);
        }
        let part = |start: u64, last: u64| Region {
            start,
            last,
            pair: old.pair.map(|pair| pair + (start - old.start)),
            ..old
        };
        self.regions[index] = Region {
            region_type,
            attributes: new_attributes,
            ..part(start, last)
        };
        if old.last != last {
            self.add(index + 1, part(last + 1, old.last));
        }
        if old.start != start {
            self.add(index, part(old.start, start - 1));
        }
        Ok(())
    }

    fn add(&mut self, index: usize, region: Region) {
        assert!(self.count < N, "there are too many memory regions");
        self.regions[index..=self.count].rotate_right(1);
        self.regions[index] = region;
        self.count += 1;
    }

    /// Returns the region at an address to change its pair or to add attributes.
    #[doc(alias = "FindModifiable")]
    fn find_mut(&mut self, address: u64) -> Option<&mut Region> {
        self.position(address).map(|index| &mut self.regions[index])
    }

    /// Changes where the memory of a region is in the other address space.
    ///
    /// # Panics
    ///
    /// Panics if no region is there. The next function does the same.
    #[doc(alias = "SetPairAddress")]
    pub fn set_pair(&mut self, address: u64, pair: u64) {
        self.find_mut(address)
            .expect("the address is in a region")
            .pair = Some(pair);
    }

    #[doc(alias = "SetTypeAttribute")]
    pub fn add_to_type(&mut self, address: u64, attribute: RegionType) {
        let region = self.find_mut(address).expect("the address is in a region");
        region.region_type = region.region_type | attribute;
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;

    #[test]
    fn regions_are_split() {
        let mut tree = RegionTree::<8>::new(0, u64::MAX);
        tree.insert(0x1000, 0x4000, RegionType::DRAM, 0, 0).unwrap();
        tree.set_pair(0x1000, 0x8_0000);
        let heap = RegionType::DRAM_HEAP_BASE;
        tree.insert(0x2000, 0x1000, heap, 7, 0).unwrap();
        let starts: Vec<_> = tree.iter().map(|region| region.start).collect();
        assert_eq!(starts, [0, 0x1000, 0x2000, 0x3000, 0x5000]);
        let region = tree.find(0x2FFF).unwrap();
        assert_eq!((region.size(), region.attributes), (0x1000, 7));
        assert_eq!(region.pair, Some(0x8_1000));
        assert_eq!(tree.find(0x3000).unwrap().pair, Some(0x8_2000));
        assert_eq!(tree.find_type(heap), Some(region));
        assert_eq!(tree.extents(RegionType::DRAM), 0x1000..0x5000);
        assert_eq!(tree.derived_from(RegionType::DRAM).count(), 3);

        assert!(tree.is_derived_range(0x1800, 0x3800, RegionType::DRAM));
        assert!(!tree.is_derived_range(0x1800, 0x3801, RegionType::DRAM));
        assert!(!tree.is_derived_range(0x1800, 0x1000, heap));
        assert_eq!(tree.parts(0xFFF, 0x1002).unwrap().len(), 3);
        assert_eq!(tree.parts(u64::MAX, 1).unwrap().len(), 1);
        assert_eq!((tree.parts(1, 0), tree.parts(u64::MAX, 2)), (None, None));
    }

    #[test]
    fn conflicts_are_found() {
        let mut tree = RegionTree::<8>::new(0, 0xFFFF);
        tree.insert(0x1000, 0x1000, RegionType::DRAM, 1, 0).unwrap();
        let dram = RegionType::DRAM_HEAP_BASE;
        assert_eq!(tree.insert(0x1000, 0x800, dram, 0, 0), Err(Conflict));
        assert_eq!(tree.insert(0x1000, 0x1001, dram, 0, 1), Err(Conflict));
        let kernel = RegionType::KERNEL_CODE;
        assert_eq!(tree.insert(0x1000, 0x800, kernel, 0, 1), Err(Conflict));
        assert_eq!(tree.regions().len(), 3);
        tree.insert(0x1000, 0x1000, dram, 0, 1).unwrap();
        assert_eq!(tree.regions().len(), 3);
    }

    #[test]
    fn types_have_names() {
        let print = |region_type: RegionType| std::format!("{region_type:?}");
        assert_eq!(print(RegionType::UART), "UART");
        let changed = RegionType::UART | RegionType::DID_KERNEL_MAP;
        assert_eq!(print(changed), "UART | 0x8000000");
        assert_eq!(
            RegionType::DRAM_KERNEL_TABLE_HEAP.for_linear_mapping(),
            RegionType::VIRTUAL_DRAM_KERNEL_TABLE_HEAP
        );
        assert_eq!(
            RegionType::DRAM_USER_POOL.for_linear_mapping(),
            RegionType::DRAM
        );
    }
}
