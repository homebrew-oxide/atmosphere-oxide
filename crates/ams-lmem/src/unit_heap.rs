// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;
use core::mem::MaybeUninit;
use core::ptr::NonNull;

use crate::HeapOptions;
use crate::memory::Memory;
use crate::units::Units;

/// The smallest alignment of a unit.
const MIN_ALIGNMENT: usize = 4;

/// A heap with blocks of one size.
///
/// Blocks are valid until they are freed or the heap is dropped.
#[doc(alias = "CreateUnitHeap")]
pub struct UnitHeap<'a> {
    units: Units<Memory<'a>>,
    alignment: usize,
}

impl<'a> UnitHeap<'a> {
    /// Creates a heap. Returns `None` if the memory is too small for a single unit.
    ///
    /// # Panics
    ///
    /// Panics if a unit is smaller than a pointer, or if the alignment is not a power of two.
    pub fn new(
        memory: &'a mut [MaybeUninit<u8>],
        unit_size: usize,
        alignment: usize,
        options: HeapOptions,
    ) -> Option<Self> {
        let (unit_size, alignment) = real_layout(unit_size, alignment);
        let memory = Memory::new(memory);
        let region = memory.region();
        let start = region.start.checked_next_multiple_of(alignment)?;
        if region.end.checked_sub(start)? < unit_size {
            return None;
        }
        let mut units = Units::new(memory, unit_size, options);
        units.add(start..region.end);
        Some(Self { units, alignment })
    }

    /// Returns how much memory a heap for `count` units needs at most.
    ///
    /// # Panics
    ///
    /// See [`Self::new`].
    #[doc(alias = "GetUnitHeapRequiredSize")]
    pub const fn required_size(unit_size: usize, count: usize, alignment: usize) -> usize {
        let (unit_size, alignment) = real_layout(unit_size, alignment);
        alignment - 1 + count * unit_size
    }

    /// Adds memory that begins right behind the last unit.
    ///
    /// # Panics
    ///
    /// Panics if it begins somewhere else, or if it is too small for a unit.
    #[doc(alias = "ExtendUnitHeap")]
    pub fn extend(&mut self, memory: &'a mut [MaybeUninit<u8>]) {
        assert!(memory.len() >= self.units.unit_size, "too small for a unit");
        let start = self.units.region.end;
        assert_eq!(memory.as_ptr().addr(), start, "not behind the last unit");
        self.units.links.extend(memory);
        let end = self.units.links.region().end;
        self.units.add(start..end);
    }

    /// Allocates a unit. The content is undefined without [`HeapOptions::zero_allocated`].
    #[doc(alias = "AllocateFromUnitHeap")]
    pub fn allocate(&mut self) -> Option<NonNull<u8>> {
        let unit = self.units.allocate()?;
        Some(self.units.links.block(unit))
    }

    /// Frees a unit.
    ///
    /// # Safety
    ///
    /// The unit must come from this heap and be in use. Nothing may access it afterwards.
    #[doc(alias = "FreeToUnitHeap")]
    pub unsafe fn free(&mut self, unit: NonNull<u8>) {
        self.units.free(unit.addr().get());
    }

    /// Makes every allocation fail until a unit is freed.
    #[doc(alias = "InvalidateUnitHeap")]
    pub fn forget_free_units(&mut self) {
        self.units.clear_free();
    }

    /// Returns whether an address is in one of the units.
    #[doc(alias = "ContainsAddress")]
    pub fn contains(&self, address: *const u8) -> bool {
        self.units.region.contains(&address.addr())
    }

    #[doc(alias = "GetUnitHeapUnitSize")]
    pub fn unit_size(&self) -> usize {
        self.units.unit_size
    }

    #[doc(alias = "GetUnitHeapAlignment")]
    pub fn alignment(&self) -> usize {
        self.alignment
    }

    /// Counts the free units, which takes time that grows with their number.
    #[doc(alias = "GetUnitHeapFreeCount")]
    pub fn free_count(&self) -> usize {
        self.units.free_count()
    }

    #[doc(alias = "GetUnitHeapUsedCount")]
    pub fn used_count(&self) -> usize {
        self.units.used
    }
}

const fn real_layout(unit_size: usize, alignment: usize) -> (usize, usize) {
    assert!(unit_size >= size_of::<usize>(), "the units are too small");
    assert!(alignment.is_power_of_two());
    let alignment = if alignment < MIN_ALIGNMENT {
        MIN_ALIGNMENT
    } else {
        alignment
    };
    (unit_size.next_multiple_of(alignment), alignment)
}

impl fmt::Debug for UnitHeap<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UnitHeap")
            .field("region", &self.units.region)
            .field("unit_size", &self.units.unit_size)
            .field("used", &self.units.used)
            .finish_non_exhaustive()
    }
}
