// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Pages for the first page tables and the first stacks.

use ams_kern_core::address::{PAGE_SIZE, PhysicalAddress};
use bytemuck::{Pod, Zeroable};

use crate::machine::{Machine, WORD_SIZE, clear, random_between};

/// Something that has empty pages for page tables.
#[doc(alias = "IsInitialPageAllocator")]
pub trait Pages {
    /// Returns a page that only contains zeros.
    ///
    /// # Panics
    ///
    /// Panics if there is none.
    fn allocate_page(&mut self, machine: &mut impl Machine) -> PhysicalAddress;
}

/// How much the memory of a [`PageAllocator`] grows at once.
#[doc(alias = "FreeUnitSize")]
const GROWTH: usize = 64 * PAGE_SIZE;

/// Hands out pages from random places in a range of memory that grows.
///
/// The loader starts it, and the kernel continues with the same one. The first two
/// words of each free chunk are the address of the next one and the size.
#[doc(alias = "KInitialPageAllocator")]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct PageAllocator {
    start: u64,
    end: u64,
    first_free: u64,
}

#[derive(Clone, Copy)]
struct Chunk {
    start: PhysicalAddress,
    size: usize,
    next: PhysicalAddress,
}

impl Chunk {
    fn load(machine: &impl Machine, start: PhysicalAddress) -> Option<Self> {
        (!start.is_null()).then(|| Self {
            start,
            size: machine.read(start + WORD_SIZE) as usize,
            next: PhysicalAddress::new(machine.read(start)),
        })
    }

    fn store(self, machine: &mut impl Machine) {
        machine.write(self.start, self.next.get());
        machine.write(self.start + WORD_SIZE, self.size as u64);
    }

    fn end(self) -> PhysicalAddress {
        self.start + self.size
    }
}

impl PageAllocator {
    /// `start` is where the memory begins. The range must be free for as long as
    /// it can grow.
    pub const fn new(start: PhysicalAddress) -> Self {
        Self {
            start: start.get(),
            end: start.get(),
            first_free: 0,
        }
    }

    /// Returns the end of the memory that this uses until now.
    pub const fn end(&self) -> PhysicalAddress {
        PhysicalAddress::new(self.end)
    }

    fn chunks<'a, M: Machine>(&self, machine: &'a M) -> impl Iterator<Item = Chunk> + use<'a, M> {
        let first = Chunk::load(machine, PhysicalAddress::new(self.first_free));
        core::iter::successors(first, |chunk| Chunk::load(machine, chunk.next))
    }

    /// Changes which chunk comes after `previous`, or which one is the first.
    fn link(&mut self, machine: &mut impl Machine, previous: Option<Chunk>, next: PhysicalAddress) {
        match previous {
            Some(previous) => Chunk { next, ..previous }.store(machine),
            None => self.first_free = next.get(),
        }
    }

    /// Returns `size` bytes that are zero, at a random multiple of `size`.
    #[doc(alias = "Allocate")]
    pub fn allocate(&mut self, machine: &mut impl Machine, size: usize) -> PhysicalAddress {
        assert!(size.is_power_of_two() && size >= PAGE_SIZE);
        let fits = |chunk: Chunk| chunk.start.align_up(size) + size <= chunk.end();
        while !self.chunks(machine).any(fits) {
            let end = self.end();
            self.free(machine, end, GROWTH);
            self.end += GROWTH as u64;
        }
        let first = PhysicalAddress::new(self.start).align_up(size);
        let last = (self.end().align_down(size) - first) / size - 1;
        loop {
            let index = random_between(machine, 0, last as u64) as usize;
            let address = first + index * size;
            if self.take(machine, address, size) {
                clear(machine, address, size);
                return address;
            }
        }
    }

    /// Removes a range from the free memory, if all of it is free.
    #[doc(alias = "TryAllocate")]
    fn take(&mut self, machine: &mut impl Machine, start: PhysicalAddress, size: usize) -> bool {
        let end = start + size;
        let mut previous = None;
        let around = self.chunks(machine).find(|&chunk| {
            let is_around = chunk.start <= start && end <= chunk.end();
            if !is_around {
                previous = Some(chunk);
            }
            is_around
        });
        let Some(chunk) = around else {
            return false;
        };
        let mut next = chunk.next;
        if end < chunk.end() {
            let after = Chunk {
                start: end,
                size: chunk.end() - end,
                next,
            };
            after.store(machine);
            next = end;
        }
        if chunk.start < start {
            let before = Chunk {
                size: start - chunk.start,
                next,
                ..chunk
            };
            before.store(machine);
        } else {
            self.link(machine, previous, next);
        }
        true
    }

    /// Adds a range to the free memory.
    #[doc(alias = "Free")]
    pub fn free(&mut self, machine: &mut impl Machine, start: PhysicalAddress, size: usize) {
        let previous = self
            .chunks(machine)
            .take_while(|chunk| chunk.start < start)
            .last();
        let next = previous.map_or(PhysicalAddress::new(self.first_free), |chunk| chunk.next);
        let mut chunk = Chunk { start, size, next };
        if let Some(next) = Chunk::load(machine, next).filter(|next| next.start == chunk.end()) {
            chunk.size += next.size;
            chunk.next = next.next;
        }
        match previous.filter(|previous| previous.end() == start) {
            Some(previous) => Chunk {
                size: previous.size + chunk.size,
                next: chunk.next,
                ..previous
            }
            .store(machine),
            None => {
                chunk.store(machine);
                self.link(machine, previous, start);
            }
        }
    }
}

impl Pages for PageAllocator {
    fn allocate_page(&mut self, machine: &mut impl Machine) -> PhysicalAddress {
        self.allocate(machine, PAGE_SIZE)
    }
}

/// A few pages that were allocated before.
///
/// The free chunks of a [`PageAllocator`] cannot be reached anymore while the
/// identity mapping changes.
#[doc(alias = "KInitialPageAllocatorForFinalizeIdentityMapping")]
#[derive(Debug)]
pub struct SparePages<const N: usize> {
    pages: [PhysicalAddress; N],
    remaining: usize,
}

impl<const N: usize> SparePages<N> {
    pub fn new(machine: &mut impl Machine, pages: &mut impl Pages) -> Self {
        Self {
            pages: core::array::from_fn(|_| pages.allocate_page(machine)),
            remaining: N,
        }
    }
}

impl<const N: usize> Pages for SparePages<N> {
    fn allocate_page(&mut self, _machine: &mut impl Machine) -> PhysicalAddress {
        self.remaining = self
            .remaining
            .checked_sub(1)
            .expect("there are enough spare pages");
        self.pages[self.remaining]
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;
    use crate::testing::Simulated;

    const START: PhysicalAddress = PhysicalAddress::new(0x8138_0000);

    fn free_size(allocator: &PageAllocator, machine: &Simulated) -> usize {
        let chunks: Vec<_> = allocator.chunks(machine).collect();
        // Neighbors are always one chunk.
        assert!(
            chunks
                .windows(2)
                .all(|pair| pair[0].end() < pair[1].start && pair[0].next == pair[1].start)
        );
        chunks.iter().map(|chunk| chunk.size).sum()
    }

    #[test]
    fn pages_are_random_empty_and_unique() {
        let mut machine = Simulated::new(START, 0x20_0000);
        let mut allocator = PageAllocator::new(START);
        let mut pages: Vec<_> = (0..200)
            .map(|index| {
                let page = allocator.allocate_page(&mut machine);
                for offset in (0..PAGE_SIZE).step_by(WORD_SIZE) {
                    assert_eq!(machine.read(page + offset), 0);
                    machine.write(page + offset, u64::MAX);
                }
                assert_eq!(
                    free_size(&allocator, &machine),
                    (allocator.end() - START) - (index + 1) * PAGE_SIZE
                );
                page
            })
            .collect();
        assert!(!pages.is_sorted());
        pages.sort_unstable();
        pages.dedup();
        assert_eq!(pages.len(), 200);
        assert_eq!(allocator.end(), START + 4 * GROWTH);
    }

    #[test]
    fn freed_pages_join_their_neighbors() {
        let mut machine = Simulated::new(START, 0x20_0000);
        let mut allocator = PageAllocator::new(START);
        let mut pages: Vec<_> = (0..64)
            .map(|_| allocator.allocate_page(&mut machine))
            .collect();
        assert_eq!(free_size(&allocator, &machine), 0);
        while let Some(page) = pages.pop() {
            allocator.free(&mut machine, page, PAGE_SIZE);
            free_size(&allocator, &machine);
        }
        assert_eq!(allocator.chunks(&machine).count(), 1);
        assert_eq!(free_size(&allocator, &machine), GROWTH);
    }

    #[test]
    fn larger_blocks_are_aligned() {
        let mut machine = Simulated::new(START, 0x20_0000);
        let mut allocator = PageAllocator::new(START + PAGE_SIZE);
        let block = allocator.allocate(&mut machine, 0x4_0000);
        assert!(block.is_aligned(0x4_0000));
        // One unit is not enough, because it does not start at such an address.
        assert_eq!(allocator.end(), START + PAGE_SIZE + 2 * GROWTH);
    }

    #[test]
    #[should_panic(expected = "enough spare pages")]
    fn spare_pages_run_out() {
        let mut machine = Simulated::new(START, 0x20_0000);
        let mut allocator = PageAllocator::new(START);
        let mut spare = SparePages::<2>::new(&mut machine, &mut allocator);
        let first = spare.allocate_page(&mut machine);
        assert_ne!(first, spare.allocate_page(&mut machine));
        spare.allocate_page(&mut machine);
    }
}
