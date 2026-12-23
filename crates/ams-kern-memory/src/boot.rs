// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Memory for objects that exist as long as the kernel runs.

use core::mem::MaybeUninit;

use ams_kern_core::address::VirtualAddress;

use crate::random::Random;

type Bytes = &'static mut [MaybeUninit<u8>];

/// The most values that a [`BootAllocator`] can separate with gaps.
pub const MAX_GAPS: usize = 32;

/// Hands out parts of a range of memory, which are never freed.
///
/// With [`BootAllocator::with_gaps`] there is a gap of a random size before each
/// part, so nobody can guess the addresses. The gaps are not lost, see
/// [`BootAllocator::finish`].
#[derive(Debug)]
pub struct BootAllocator {
    rest: Bytes,
    /// The gaps that are still to come, the next one last.
    gaps: [usize; MAX_GAPS],
    num_gaps: usize,
    spare: SpareMemory,
}

/// Takes over a range of memory from the time before the kernel has started.
///
/// # Safety
///
/// The range must be mapped as normal memory that can be read and written.
/// Nothing else may ever use it.
#[allow(unsafe_code)]
pub unsafe fn claim(start: VirtualAddress, size: usize) -> &'static mut [MaybeUninit<u8>] {
    let start = core::ptr::with_exposed_provenance_mut(start.get() as usize);
    // SAFETY: The caller guarantees this. Uninitialized bytes can have any value.
    unsafe { core::slice::from_raw_parts_mut(start, size) }
}

/// Splits the start of `memory` into bytes before the alignment of `T` and
/// `count` values.
#[allow(unsafe_code)]
fn split_values<T>(
    memory: Bytes,
    count: usize,
) -> Result<(Bytes, &'static mut [MaybeUninit<T>], Bytes), Bytes> {
    let before = memory.as_ptr().align_offset(align_of::<T>());
    let Some(end) = size_of::<T>()
        .checked_mul(count)
        .and_then(|size| size.checked_add(before))
        .filter(|&end| end <= memory.len())
    else {
        return Err(memory);
    };
    let (memory, after) = memory.split_at_mut(end);
    let (before, values) = memory.split_at_mut(before);
    // SAFETY: Neither type has a rule for its bytes.
    let (_, values, _) = unsafe { values.align_to_mut::<MaybeUninit<T>>() };
    assert_eq!(values.len(), if size_of::<T>() == 0 { 0 } else { count });
    Ok((before, values, after))
}

impl BootAllocator {
    pub fn new(memory: &'static mut [MaybeUninit<u8>]) -> Self {
        Self {
            rest: memory,
            gaps: [0; MAX_GAPS],
            num_gaps: 0,
            spare: SpareMemory::default(),
        }
    }

    /// Puts gaps in front of the first `count` allocations, which are as large as
    /// `total` together.
    ///
    /// # Panics
    ///
    /// Panics if there are too many.
    #[doc(alias = "CalculateSlabHeapGapSize")]
    pub fn with_gaps(
        memory: &'static mut [MaybeUninit<u8>],
        random: &Random,
        count: usize,
        total: usize,
    ) -> Self {
        let mut allocator = Self::new(memory);
        let gaps = &mut allocator.gaps[..count];
        gaps.fill_with(|| random.up_to(total));
        gaps.sort_unstable_by(|a, b| b.cmp(a));
        // Each gap is the distance between two of the random places.
        for index in 1..count {
            gaps[index - 1] -= gaps[index];
        }
        allocator.num_gaps = count;
        allocator
    }

    /// # Panics
    ///
    /// Panics if there is not enough memory.
    #[doc(alias = "InitializeSlabHeap")]
    pub fn allocate<T>(&mut self, count: usize) -> &'static mut [MaybeUninit<T>] {
        if let Some(last) = self.num_gaps.checked_sub(1) {
            self.num_gaps = last;
            let (gap, rest) = core::mem::take(&mut self.rest).split_at_mut(self.gaps[last]);
            self.rest = rest;
            self.spare.add(gap);
        }
        let memory = core::mem::take(&mut self.rest);
        let Ok((before, values, after)) = split_values(memory, count) else {
            panic!("there is not enough memory for {count} values");
        };
        self.spare.add(before);
        self.rest = after;
        values
    }

    /// Returns how many bytes are left.
    pub fn remaining(&self) -> usize {
        self.rest.len()
    }

    /// Returns the gaps and everything that is left.
    pub fn finish(mut self) -> SpareMemory {
        self.spare.add(self.rest);
        self.spare
    }
}

const MAX_CHUNKS: usize = 2 * MAX_GAPS;

/// Small pieces of memory that are left over.
#[doc(alias = "KUnusedSlabMemory")]
#[derive(Debug)]
pub struct SpareMemory {
    chunks: [Bytes; MAX_CHUNKS],
}

impl SpareMemory {
    /// Upstream keeps the size and three links in each chunk, so anything smaller
    /// is lost there.
    const MIN_SIZE: usize = 0x20;

    /// Adds memory. A chunk is lost if it is tiny or if there are too many of
    /// them.
    #[doc(alias = "FreeUnusedSlabMemory")]
    pub fn add(&mut self, memory: &'static mut [MaybeUninit<u8>]) {
        if memory.len() < Self::MIN_SIZE {
            return;
        }
        let smallest = self.chunks.iter_mut().min_by_key(|chunk| chunk.len());
        if let Some(chunk) = smallest.filter(|chunk| chunk.len() < memory.len()) {
            *chunk = memory;
        }
    }

    /// Takes memory for some values from the smallest chunk that is large enough.
    #[doc(alias = "AllocateUnusedSlabMemory")]
    pub fn allocate<T>(&mut self, count: usize) -> Option<&'static mut [MaybeUninit<T>]> {
        self.chunks.sort_unstable_by_key(|chunk| chunk.len());
        for index in 0..MAX_CHUNKS {
            match split_values(core::mem::take(&mut self.chunks[index]), count) {
                Ok((before, values, after)) => {
                    self.add(before);
                    self.add(after);
                    return Some(values);
                }
                Err(chunk) => self.chunks[index] = chunk,
            }
        }
        None
    }

    /// Returns the size of all chunks.
    pub fn size(&self) -> usize {
        self.chunks.iter().map(|chunk| chunk.len()).sum()
    }
}

impl Default for SpareMemory {
    fn default() -> Self {
        Self {
            chunks: core::array::from_fn(|_| Default::default()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;
    use crate::random::tests::fixed;

    fn memory(size: usize) -> Bytes {
        Vec::leak(std::vec![MaybeUninit::uninit(); size])
    }

    fn range<T>(values: &[MaybeUninit<T>]) -> (usize, usize) {
        let start = values.as_ptr().addr();
        (start, start + size_of_val(values))
    }

    #[test]
    fn values_are_aligned_and_separate() {
        let mut boot = BootAllocator::new(memory(0x1000));
        let bytes = range(boot.allocate::<u8>(3));
        let words = range(boot.allocate::<u64>(5));
        let halves = range(boot.allocate::<u16>(1));
        assert_eq!(words.0 % align_of::<u64>(), 0);
        assert!(bytes.1 <= words.0 && words.1 <= halves.0);
        assert!(boot.allocate::<u32>(0).is_empty());
        assert!(boot.remaining() < 0x1000 - 45);
    }

    #[test]
    #[should_panic(expected = "not enough memory")]
    fn too_large_requests_stop_the_kernel() {
        BootAllocator::new(memory(16)).allocate::<u8>(17);
    }

    #[test]
    fn gaps_are_used_later() {
        const TOTAL: usize = 0x4000;
        let memory = memory(TOTAL + 0x1000);
        let start = range(memory).0;
        let mut boot = BootAllocator::with_gaps(memory, &fixed(), 8, TOTAL);
        let mut parts: Vec<_> = (0..8).map(|_| range(boot.allocate::<u64>(4))).collect();
        assert!(parts.iter().any(|part| part.0 != start));
        assert!(parts.windows(2).all(|pair| pair[0].1 <= pair[1].0));

        let mut spare = boot.finish();
        let size = spare.size();
        assert!(size > TOTAL + 0x1000 - 0x400);
        while let Some(part) = spare.allocate::<u64>(8) {
            parts.push(range(part));
        }
        parts.sort_unstable();
        assert!(parts.windows(2).all(|pair| pair[0].1 <= pair[1].0));
        assert!(parts.len() > 8 + size / 64 - 32);
    }
}
