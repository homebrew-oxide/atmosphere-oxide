// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The memory behind the addresses that the bookkeeping uses.

use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::ops::Range;
use core::ptr::{self, NonNull};

use crate::blocks::{Header, Store};
use crate::units::Links;

/// Memory that was lent for `'a`, and that only the heap and the owners of its blocks use.
///
/// The bookkeeping only loads what it has stored, because it gets all addresses from its own records
/// or from callers that promise to pass a block in use. It only writes to memory that no block uses.
#[derive(Debug)]
pub struct Memory<'a> {
    region: Range<usize>,
    lent: PhantomData<&'a mut [MaybeUninit<u8>]>,
}

// SAFETY: This is like a mutable slice of bytes.
unsafe impl Send for Memory<'_> {}
// SAFETY: Shared access only reads records.
unsafe impl Sync for Memory<'_> {}

impl<'a> Memory<'a> {
    pub const EMPTY: Self = Self {
        region: 0..0,
        lent: PhantomData,
    };

    pub fn new(memory: &'a mut [MaybeUninit<u8>]) -> Self {
        let Range { start, end } = memory.as_mut_ptr_range();
        Self {
            region: start.expose_provenance()..end.addr(),
            lent: PhantomData,
        }
    }

    pub fn region(&self) -> Range<usize> {
        self.region.clone()
    }

    /// Adds memory that begins where this ends.
    ///
    /// # Panics
    ///
    /// Panics if it begins somewhere else.
    pub fn extend(&mut self, memory: &'a mut [MaybeUninit<u8>]) {
        let Range { start, end } = Memory::new(memory).region;
        assert_eq!(start, self.region.end, "the memory is somewhere else");
        self.region.end = end;
    }

    fn pointer<T>(&self, address: usize) -> *mut T {
        let is_inside = self.region.start <= address
            && address <= self.region.end
            && size_of::<T>() <= self.region.end - address;
        assert!(is_inside, "the heap is damaged");
        ptr::with_exposed_provenance_mut(address)
    }

    /// Returns a pointer to a block.
    pub fn block(&self, address: usize) -> NonNull<u8> {
        NonNull::new(self.pointer(address)).expect("the heap is damaged")
    }

    /// Gives back a part of the memory.
    ///
    /// # Safety
    ///
    /// The heap must never use the region again.
    pub unsafe fn give_back(&self, region: Range<usize>) -> &'a mut [MaybeUninit<u8>] {
        assert!(region.end <= self.region.end, "the heap is damaged");
        let start = self.pointer(region.start);
        // SAFETY: The region is a part of the memory that was lent for `'a`, and the caller makes
        // sure that nothing else uses it.
        unsafe { core::slice::from_raw_parts_mut(start, region.len()) }
    }

    pub fn fill_words(&mut self, region: Range<usize>, pattern: u32) {
        for address in region.step_by(size_of::<u32>()) {
            // SAFETY: The pointer is inside of the memory, and no block uses it.
            unsafe { self.pointer::<u32>(address).write_unaligned(pattern) };
        }
    }
}

impl Store for Memory<'_> {
    fn load(&self, address: usize) -> Header {
        // SAFETY: The pointer is inside of the memory, and there is a header.
        unsafe { self.pointer::<Header>(address).read_unaligned() }
    }

    fn store(&mut self, address: usize, header: Header) {
        // SAFETY: The pointer is inside of the memory, and no block uses it.
        unsafe { self.pointer::<Header>(address).write_unaligned(header) };
    }

    fn fill(&mut self, region: Range<usize>, pattern: u32) {
        self.fill_words(region, pattern);
    }
}

impl Links for Memory<'_> {
    fn load(&self, unit: usize) -> usize {
        // SAFETY: The pointer is inside of the memory, and there is a link.
        unsafe { self.pointer::<usize>(unit).read_unaligned() }
    }

    fn store(&mut self, unit: usize, next: usize) {
        // SAFETY: The pointer is inside of the memory, and no block uses it.
        unsafe { self.pointer::<usize>(unit).write_unaligned(next) };
    }

    fn fill(&mut self, region: Range<usize>, pattern: u32) {
        self.fill_words(region, pattern);
    }
}
