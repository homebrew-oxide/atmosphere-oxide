// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The bookkeeping of the heap with blocks of one size.

use core::ops::Range;

use crate::HeapOptions;

/// The memory of a heap. Every free unit starts with the address of the next one.
pub trait Links {
    /// Returns what was stored at the start of a unit.
    fn load(&self, unit: usize) -> usize;
    fn store(&mut self, unit: usize, next: usize);
    /// Fills memory that no unit uses.
    fn fill(&mut self, region: Range<usize>, pattern: u32);
}

/// The units in a region of memory.
#[derive(Debug)]
#[doc(alias = "UnitHeapHead")]
pub struct Units<L> {
    pub links: L,
    /// The units, without what is left over at the end.
    pub region: Range<usize>,
    /// The address of the first free unit, or zero.
    first_free: usize,
    pub unit_size: usize,
    pub used: usize,
    options: HeapOptions,
}

impl<L: Links> Units<L> {
    pub const fn new(links: L, unit_size: usize, options: HeapOptions) -> Self {
        Self {
            links,
            region: 0..0,
            first_free: 0,
            unit_size,
            used: 0,
            options,
        }
    }

    fn fill(&mut self, region: Range<usize>, pattern: Option<u32>) {
        if let Some(pattern) = pattern {
            self.links.fill(region, pattern);
        }
    }

    /// Adds as many units as fit, behind the free ones.
    #[doc(alias = "ExtendUnitHeap")]
    pub fn add(&mut self, region: Range<usize>) {
        let count = region.len() / self.unit_size;
        let region = region.start..region.start + count * self.unit_size;
        self.fill(region.clone(), self.options.unallocated());

        let mut last = self.first_free;
        while last != 0 && self.links.load(last) != 0 {
            last = self.links.load(last);
        }
        for unit in region.clone().step_by(self.unit_size) {
            match last {
                0 => self.first_free = unit,
                last => self.links.store(last, unit),
            }
            self.links.store(unit, 0);
            last = unit;
        }
        self.region = match self.region.is_empty() {
            true => region,
            false => self.region.start..region.end,
        };
    }

    #[doc(alias = "AllocateFromUnitHeap")]
    pub fn allocate(&mut self) -> Option<usize> {
        let unit = self.first_free;
        if unit == 0 {
            return None;
        }
        self.first_free = self.links.load(unit);
        self.used += 1;
        self.fill(unit..unit + self.unit_size, self.options.allocated());
        Some(unit)
    }

    #[doc(alias = "FreeToUnitHeap")]
    pub fn free(&mut self, unit: usize) {
        let is_unit = self.region.contains(&unit)
            && (unit - self.region.start).is_multiple_of(self.unit_size);
        assert!(is_unit, "the block is not in this heap");
        self.fill(unit..unit + self.unit_size, self.options.freed());
        self.links.store(unit, self.first_free);
        self.first_free = unit;
        self.used -= 1;
    }

    /// Forgets all free units.
    #[doc(alias = "InvalidateUnitHeap")]
    pub fn clear_free(&mut self) {
        self.first_free = 0;
    }

    /// Counts the free units.
    #[doc(alias = "GetUnitHeapFreeCount")]
    pub fn free_count(&self) -> usize {
        let next = |&unit: &usize| Some(self.links.load(unit)).filter(|&next| next != 0);
        core::iter::successors(Some(self.first_free).filter(|&unit| unit != 0), next).count()
    }
}
