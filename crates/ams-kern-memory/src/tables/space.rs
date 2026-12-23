// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Which part of an address space is for what.

use ams_kern_core::address::ProcessAddress;
use ams_results::{Error, svc};
use ams_svc::memory_map::arm64 as map;
use ams_svc::{CreateProcessParameterFlag as Flags, MemoryState};
use ams_util::{GIB, MIB};

use crate::random::Random;

const REGION_ALIGNMENT: usize = 2 * MIB;

/// A kind of region that the kernel has fixed numbers for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "KAddressSpaceInfo::Type")]
pub enum RegionKind {
    MapSmall,
    MapLarge,
    MapHuge,
    Heap,
    Alias,
    Stack,
}

/// Sizes that depend on how much memory the console has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RegionSizes {
    pub heap_39: usize,
    pub alias_39: usize,
    pub heap_42: usize,
}

impl RegionSizes {
    /// The sizes before the kernel knows the size of the memory.
    pub const DEFAULT: Self = Self {
        heap_39: map::MEMORY_REGION_HEAP_39_SIZE as usize,
        alias_39: map::MEMORY_REGION_ALIAS_39_SIZE as usize,
        heap_42: 0,
    };

    /// Returns the sizes for a number of bytes in the pools of processes.
    pub fn for_memory_size(size: usize) -> Self {
        let size = size.next_multiple_of(GIB);
        let heap_39 = size.clamp(8 * GIB, 32 * GIB);
        Self {
            heap_39,
            alias_39: (heap_39 * 8).min(128 * GIB),
            heap_42: size.min(128 * GIB),
        }
    }
}

/// The address space that a process asks for.
#[derive(Clone, Copy, Debug)]
#[doc(alias = "KAddressSpaceInfo")]
pub struct AddressSpace {
    space: Flags,
    sizes: RegionSizes,
}

impl AddressSpace {
    /// # Panics
    ///
    /// Panics if there is no such address space.
    pub fn new(flags: Flags, sizes: &RegionSizes) -> Self {
        let space = Self {
            space: flags.address_space(),
            sizes: *sizes,
        };
        space.width();
        space
    }

    /// Returns the number of bits of an address.
    #[doc(alias = "GetAddressSpaceWidth")]
    pub fn width(&self) -> u32 {
        match self.space {
            space if space == Flags::ADDRESS_SPACE_32_BIT => 32,
            space if space == Flags::ADDRESS_SPACE_64_BIT_36 => 36,
            space if space == Flags::ADDRESS_SPACE_32_BIT_NO_RESERVED => 32,
            space if space == Flags::ADDRESS_SPACE_64_BIT_39 => 39,
            space if space == Flags::ADDRESS_SPACE_64_BIT_42 => 42,
            space => panic!("there is no address space {space:?}"),
        }
    }

    /// Returns the start of a region that is always at the same place.
    ///
    /// # Panics
    ///
    /// Panics if this address space has no such region, here and in
    /// [`AddressSpace::size`].
    #[doc(alias = "GetAddressSpaceStart")]
    pub fn start(&self, kind: RegionKind) -> ProcessAddress {
        let start = match (self.width(), kind) {
            (32, RegionKind::MapSmall) => map::SMALL_MAP_32_START,
            (32, RegionKind::MapLarge) => map::LARGE_MAP_32_START,
            (36, RegionKind::MapSmall) => map::SMALL_MAP_36_START,
            (36, RegionKind::MapLarge) => map::LARGE_MAP_36_START,
            (39, RegionKind::MapHuge) => map::MAP_39_START,
            (42, RegionKind::MapHuge) => map::MAP_42_START,
            _ => panic!("{self:?} has no place for {kind:?}"),
        };
        ProcessAddress::new(start)
    }

    #[doc(alias = "GetAddressSpaceSize")]
    pub fn size(&self, kind: RegionKind) -> usize {
        // Without reserved regions, the heap gets what others use for aliases.
        let has_no_alias = self.space == Flags::ADDRESS_SPACE_32_BIT_NO_RESERVED;
        let size = match (self.width(), kind) {
            (32, RegionKind::MapSmall) => map::SMALL_MAP_32_SIZE,
            (32, RegionKind::MapLarge) => map::LARGE_MAP_32_SIZE,
            (32, RegionKind::Heap) if has_no_alias => {
                map::MEMORY_REGION_HEAP_32_SIZE + map::MEMORY_REGION_ALIAS_32_SIZE
            }
            (32, RegionKind::Heap) => map::MEMORY_REGION_HEAP_32_SIZE,
            (32, RegionKind::Alias) if has_no_alias => 0,
            (32, RegionKind::Alias) => map::MEMORY_REGION_ALIAS_32_SIZE,
            (36, RegionKind::MapSmall) => map::SMALL_MAP_36_SIZE,
            (36, RegionKind::MapLarge) => map::LARGE_MAP_36_SIZE,
            (36, RegionKind::Heap) => map::MEMORY_REGION_HEAP_36_SIZE,
            (36, RegionKind::Alias) => map::MEMORY_REGION_ALIAS_36_SIZE,
            (39, RegionKind::MapHuge) => map::MAP_39_SIZE,
            (39, RegionKind::MapSmall) => map::MEMORY_REGION_SMALL_39_SIZE,
            (39, RegionKind::Heap) => self.sizes.heap_39 as u64,
            (39, RegionKind::Alias) => self.sizes.alias_39 as u64,
            (39, RegionKind::Stack) => map::MEMORY_REGION_STACK_39_SIZE,
            (42, RegionKind::MapHuge) => map::MAP_42_SIZE,
            (42, RegionKind::MapSmall) => map::MEMORY_REGION_SMALL_42_SIZE,
            (42, RegionKind::Heap) => self.sizes.heap_42 as u64,
            (42, RegionKind::Alias) => map::MEMORY_REGION_ALIAS_42_SIZE,
            (42, RegionKind::Stack) => map::MEMORY_REGION_STACK_42_SIZE,
            _ => panic!("{self:?} has no region for {kind:?}"),
        };
        size as usize
    }

    /// Returns the end of all addresses.
    pub fn end(&self) -> ProcessAddress {
        ProcessAddress::new(1 << self.width())
    }
}

/// A range of virtual addresses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub start: ProcessAddress,
    pub end: ProcessAddress,
}

impl Region {
    const NONE: Self = Self {
        start: ProcessAddress::NULL,
        end: ProcessAddress::NULL,
    };

    pub fn new(start: ProcessAddress, size: usize) -> Self {
        Self {
            start,
            end: start + size,
        }
    }

    pub fn size(&self) -> usize {
        self.end - self.start
    }

    pub fn is_empty(&self) -> bool {
        self.start == self.end
    }

    /// Returns whether all of a range that is not empty is in the region.
    #[doc(alias = "Contains")]
    pub fn contains(&self, address: ProcessAddress, size: usize) -> bool {
        size != 0
            && !self.is_empty()
            && self.start <= address
            && address
                .checked_add(size - 1)
                .is_some_and(|last| last < self.end)
    }

    pub(super) fn overlaps(&self, address: ProcessAddress, size: usize) -> bool {
        !self.is_empty() && address < self.end && self.start < address + size
    }
}

/// All regions of an address space.
#[derive(Clone, Debug)]
pub(super) struct Regions {
    pub all: Region,
    kernel_map: Region,
    stack: Region,
    pub alias: Region,
    pub heap: Region,
    shadow_stack: Region,
    code: Region,
    alias_code: Region,
    /// How much larger the region for aliases is than usual.
    pub alias_extra_size: usize,
}

/// The regions whose place is random. Without randomness, they have this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[doc(alias = "RegionType")]
enum Movable {
    KernelMap,
    Stack,
    Alias,
    Heap,
    ShadowStack,
}

const NUM_MOVABLE: usize = 5;

#[derive(Clone, Copy, Debug)]
#[doc(alias = "RegionLayoutInfo")]
struct Placement {
    size: usize,
    kind: Movable,
    /// Whether the region is after the code of the process.
    is_after: bool,
}

/// Swaps all pairs that are in the wrong order. Which one of two equal items comes
/// first decides about the layout, so this is not a sort from the library.
fn sort<T>(items: &mut [T], is_wrong: impl Fn(&T, &T) -> bool) {
    for first in 0..items.len() {
        for second in first + 1..items.len() {
            if is_wrong(&items[first], &items[second]) {
                items.swap(first, second);
            }
        }
    }
}

impl Regions {
    /// Returns the regions of the kernel, which only has one.
    pub fn for_kernel(all: Region) -> Self {
        Self {
            all,
            kernel_map: Region::NONE,
            stack: Region::NONE,
            alias: Region::NONE,
            heap: Region::NONE,
            shadow_stack: Region::NONE,
            code: Region::NONE,
            alias_code: Region::NONE,
            alias_extra_size: 0,
        }
    }

    /// Finds a place for all regions of a process around its code.
    pub fn for_process(
        flags: Flags,
        space: &AddressSpace,
        code: Region,
        random: &Random,
    ) -> Result<Self, Error> {
        let has_aslr = flags.contains(Flags::ENABLE_ASLR);
        let fixed = |kind| Region::new(space.start(kind), space.size(kind));
        let mut regions = Self::for_kernel(Region {
            start: ProcessAddress::NULL,
            end: space.end(),
        });
        let mut alias_size = space.size(RegionKind::Alias);
        // The code of this process, and the free parts before and after it.
        let used;
        let (before, after);
        let mut kernel_map_size = 0;
        let mut stack_size = 0;
        if space.width() >= 39 {
            regions.code = fixed(RegionKind::MapHuge);
            regions.alias_code = regions.code;
            used = Region {
                start: code.start.align_down(REGION_ALIGNMENT),
                end: code.end.align_up(REGION_ALIGNMENT),
            };
            before = Region {
                start: regions.code.start,
                end: used.start,
            };
            after = Region {
                start: used.end,
                end: regions.code.end,
            };
            if flags.contains(Flags::ENABLE_ADDRESS_SANITIZER) {
                regions.alias_extra_size = (1 << space.width()) / 8;
                alias_size += regions.alias_extra_size;
            }
            kernel_map_size = space.size(RegionKind::MapSmall);
            stack_size = space.size(RegionKind::Stack);
        } else {
            regions.code = fixed(RegionKind::MapSmall);
            after = fixed(RegionKind::MapLarge);
            regions.alias_code = Region {
                start: regions.code.start,
                end: after.end,
            };
            regions.stack = regions.code;
            regions.kernel_map = regions.code;
            used = regions.code;
            before = Region::new(regions.code.start, 0);
        }
        let shadow_stack_size = if flags.contains(Flags::ENABLE_SHADOW_STACK) {
            map::SHADOW_STACK_REGION_SIZE as usize
        } else {
            0
        };
        let heap_size = space.size(RegionKind::Heap);
        let mut movable = [Placement {
            size: 0,
            kind: Movable::KernelMap,
            is_after: false,
        }; NUM_MOVABLE];
        let mut count = 0;
        for (kind, size, is_optional) in [
            (Movable::KernelMap, kernel_map_size, true),
            (Movable::Stack, stack_size, true),
            (Movable::Alias, alias_size, false),
            (Movable::Heap, heap_size, false),
            (Movable::ShadowStack, shadow_stack_size, true),
        ] {
            if size != 0 || !is_optional {
                movable[count].kind = kind;
                movable[count].size = size;
                count += 1;
            }
        }
        let movable = &mut movable[..count];
        regions.place(movable, before, after, has_aslr, random)?;
        regions.check(movable, used);
        Ok(regions)
    }

    fn region(&mut self, kind: Movable) -> &mut Region {
        match kind {
            Movable::KernelMap => &mut self.kernel_map,
            Movable::Stack => &mut self.stack,
            Movable::Alias => &mut self.alias,
            Movable::Heap => &mut self.heap,
            Movable::ShadowStack => &mut self.shadow_stack,
        }
    }

    fn place(
        &mut self,
        movable: &mut [Placement],
        before: Region,
        after: Region,
        has_aslr: bool,
        random: &Random,
    ) -> Result<(), Error> {
        // The largest regions choose first, and each one uses the side with more
        // space.
        sort(movable, |first, second| first.size < second.size);
        let mut free = [before.size(), after.size()];
        for region in &mut *movable {
            region.is_after = free[1] >= free[0];
            let free = &mut free[usize::from(region.is_after)];
            *free = free.checked_sub(region.size).ok_or(svc::OUT_OF_MEMORY)?;
        }
        sort(movable, |first, second| first.is_after && !second.is_after);

        let num_before = movable.iter().filter(|region| !region.is_after).count();
        let (movable_before, movable_after) = movable.split_at_mut(num_before);
        let sides = [
            (movable_before, before.start, free[0]),
            (movable_after, after.start, free[1]),
        ];
        for (movable, start, free) in sides {
            let mut offsets = [0; NUM_MOVABLE];
            let offsets = &mut offsets[..movable.len()];
            if has_aslr {
                for index in 0..movable.len().saturating_sub(1) {
                    let other = random.range(index as u64, movable.len() as u64 - 1);
                    movable.swap(index, other as usize);
                }
                for offset in &mut *offsets {
                    *offset = random.up_to(free / REGION_ALIGNMENT) * REGION_ALIGNMENT;
                }
                offsets.sort_unstable();
            } else {
                sort(movable, |first, second| first.kind > second.kind);
            }
            let mut used = 0;
            for (region, offset) in movable.iter().zip(offsets) {
                *self.region(region.kind) = Region::new(start + used + *offset, region.size);
                used += region.size;
            }
        }
        Ok(())
    }

    /// # Panics
    ///
    /// Panics if regions overlap or are outside of the address space.
    fn check(&mut self, movable: &[Placement], used: Region) {
        for (index, first) in movable.iter().enumerate() {
            let region = *self.region(first.kind);
            if region.is_empty() {
                continue;
            }
            assert!(self.all.start <= region.start && region.end <= self.all.end);
            assert!(!used.overlaps(region.start, region.size()));
            for second in &movable[index + 1..] {
                let other = self.region(second.kind);
                assert!(!other.overlaps(region.start, region.size()));
            }
        }
    }

    /// Returns the region for a state.
    ///
    /// # Panics
    ///
    /// Panics if there is no such state.
    #[doc(alias = "GetRegionAddress", alias = "GetRegionSize")]
    pub fn of(&self, state: MemoryState) -> Region {
        match state {
            MemoryState::FREE | MemoryState::KERNEL => self.all,
            MemoryState::NORMAL => self.heap,
            MemoryState::IPC | MemoryState::NON_SECURE_IPC | MemoryState::NON_DEVICE_IPC => {
                self.alias
            }
            MemoryState::STACK => self.stack,
            MemoryState::STATIC | MemoryState::THREAD_LOCAL => self.kernel_map,
            MemoryState::SHADOW_STACK => self.shadow_stack,
            MemoryState::IO
            | MemoryState::SHARED
            | MemoryState::ALIAS_CODE
            | MemoryState::ALIAS_CODE_DATA
            | MemoryState::TRANSFERED
            | MemoryState::SHARED_TRANSFERED
            | MemoryState::SHARED_CODE
            | MemoryState::GENERATED_CODE
            | MemoryState::CODE_OUT
            | MemoryState::COVERAGE
            | MemoryState::INSECURE => self.alias_code,
            MemoryState::CODE | MemoryState::CODE_DATA => self.code,
            _ => panic!("{state:?} has no region"),
        }
    }

    /// Returns whether memory with a state can be at a place.
    #[doc(alias = "CanContain")]
    pub fn can_contain(&self, address: ProcessAddress, size: usize, state: MemoryState) -> bool {
        if !self.of(state).contains(address, size) {
            return false;
        }
        match state {
            MemoryState::FREE
            | MemoryState::NORMAL
            | MemoryState::IPC
            | MemoryState::NON_SECURE_IPC
            | MemoryState::NON_DEVICE_IPC
            | MemoryState::KERNEL
            | MemoryState::SHADOW_STACK => true,
            // The regions of these contain others that are only for one state.
            _ => ![self.heap, self.alias, self.shadow_stack]
                .iter()
                .any(|region| region.overlaps(address, size)),
        }
    }
}
