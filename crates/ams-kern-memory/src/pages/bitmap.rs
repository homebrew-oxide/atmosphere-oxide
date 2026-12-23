// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::sync::atomic::Ordering::Relaxed;

use ams_kern_core::address::PhysicalAddress;

use crate::linear::LinearMap;
use crate::random::BitGenerator;

const BITS: usize = u64::BITS as usize;
const WORD_SIZE: usize = size_of::<u64>();
const MAX_DEPTH: usize = 4;

/// Remembers which pages or blocks are free.
///
/// Each bit of a level says whether a word of the next level has any bits. So a
/// free block is found by reading one word of each level.
#[derive(Debug)]
#[doc(alias = "KPageBitmap")]
pub struct Bitmap {
    /// The words of each level, the smallest level first.
    levels: [PhysicalAddress; MAX_DEPTH],
    depth: usize,
    count: usize,
}

/// Returns the number of levels for a number of bits.
const fn required_depth(num_bits: usize) -> usize {
    let mut rest = num_bits / BITS;
    let mut depth = 1;
    while rest != 0 {
        rest /= BITS;
        depth += 1;
    }
    depth
}

impl Bitmap {
    /// Returns the number of bytes for a bitmap.
    #[doc(alias = "CalculateManagementOverheadSize")]
    pub const fn storage_size(num_bits: usize) -> usize {
        let mut num_words = 0;
        let mut count = num_bits;
        let mut depth = required_depth(num_bits);
        while depth != 0 {
            count = count.div_ceil(BITS);
            num_words += count;
            depth -= 1;
        }
        num_words * WORD_SIZE
    }

    /// Creates a bitmap without any set bits. The storage must be zero.
    ///
    /// # Panics
    ///
    /// Panics if the bitmap would be too large.
    pub fn new(storage: PhysicalAddress, num_bits: usize) -> Self {
        let depth = required_depth(num_bits);
        let mut levels = [PhysicalAddress::NULL; MAX_DEPTH];
        let mut next = storage;
        let mut count = num_bits;
        for level in levels[..depth].iter_mut().rev() {
            *level = next;
            count = count.div_ceil(BITS);
            next += count * WORD_SIZE;
        }
        Self {
            levels,
            depth,
            count: 0,
        }
    }

    /// Returns how many bits are set.
    #[doc(alias = "GetNumBits")]
    pub fn count(&self) -> usize {
        self.count
    }

    /// Returns a set bit. Without a source of random numbers it is the first one.
    #[doc(alias = "FindFreeBlock")]
    pub fn find(&self, memory: &LinearMap, mut random: Option<&mut BitGenerator>) -> Option<usize> {
        let mut offset = 0;
        for (depth, level) in self.levels[..self.depth].iter().enumerate() {
            let word = memory.word(*level + offset * WORD_SIZE).load(Relaxed);
            if word == 0 {
                debug_assert_eq!(depth, 0, "the level above says that there is a bit");
                return None;
            }
            let bit = match &mut random {
                Some(random) => random.select_bit(word),
                None => word.trailing_zeros(),
            };
            offset = offset * BITS + bit as usize;
        }
        Some(offset)
    }

    fn word_address(&self, index: usize) -> PhysicalAddress {
        self.levels[self.depth - 1] + index * WORD_SIZE
    }

    pub fn set(&mut self, memory: &LinearMap, offset: usize) {
        let mut offset = offset;
        for level in self.levels[..self.depth].iter().rev() {
            let word = memory.word(*level + offset / BITS * WORD_SIZE);
            let mask = 1 << (offset % BITS);
            let old = word.load(Relaxed);
            debug_assert_eq!(old & mask, 0, "the bit is already set");
            word.store(old | mask, Relaxed);
            if old != 0 {
                break;
            }
            offset /= BITS;
        }
        self.count += 1;
    }

    pub fn clear(&mut self, memory: &LinearMap, offset: usize) {
        self.clear_from(memory, self.depth, offset);
        self.count -= 1;
    }

    /// Clears a bit in the last of `depth` levels.
    fn clear_from(&self, memory: &LinearMap, depth: usize, offset: usize) {
        let mut offset = offset;
        for level in self.levels[..depth].iter().rev() {
            let word = memory.word(*level + offset / BITS * WORD_SIZE);
            let mask = 1 << (offset % BITS);
            let old = word.load(Relaxed);
            debug_assert_ne!(old & mask, 0, "the bit is not set");
            word.store(old & !mask, Relaxed);
            if old != mask {
                break;
            }
            offset /= BITS;
        }
    }

    /// Clears a range if all of its bits are set. It is either inside of a word, or
    /// consists of whole words.
    pub fn clear_range(&mut self, memory: &LinearMap, offset: usize, count: usize) -> bool {
        let first = offset / BITS;
        if count < BITS {
            let shift = offset % BITS;
            debug_assert!(shift + count <= BITS);
            let mask = ((1 << count) - 1) << shift;
            let word = memory.word(self.word_address(first));
            let old = word.load(Relaxed);
            if old & mask != mask {
                return false;
            }
            word.store(old & !mask, Relaxed);
            if old == mask {
                self.clear_from(memory, self.depth - 1, first);
            }
        } else {
            debug_assert!(offset.is_multiple_of(BITS) && count.is_multiple_of(BITS));
            let words = first..first + count / BITS;
            let word = |index| memory.word(self.word_address(index));
            if words
                .clone()
                .any(|index| word(index).load(Relaxed) != u64::MAX)
            {
                return false;
            }
            for index in words {
                word(index).store(0, Relaxed);
                self.clear_from(memory, self.depth - 1, index);
            }
        }
        self.count -= count;
        true
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use ams_util::TinyMt;

    use super::*;

    const START: PhysicalAddress = PhysicalAddress::new(0x8000_0000);

    #[test]
    fn storage_has_a_word_for_each_word_below() {
        assert_eq!(Bitmap::storage_size(63), 8);
        assert_eq!(Bitmap::storage_size(64), 2 * 8);
        assert_eq!(Bitmap::storage_size(65), 3 * 8);
        assert_eq!(Bitmap::storage_size(4096), (64 + 1 + 1) * 8);
    }

    #[test]
    fn random_operations_match_a_set() {
        const NUM_BITS: usize = 5000;
        let memory = LinearMap::simulated(START, 0x1000);
        let mut bitmap = Bitmap::new(START, NUM_BITS);
        let mut model = BTreeSet::new();
        let mut random = TinyMt::from_seed(3);
        let mut bits = BitGenerator::new(4);
        for step in 0..20_000 {
            // It fills up in the first half and gets empty in the second one.
            let offset = random.next_u32() as usize % NUM_BITS;
            let is_filling = step < 10_000;
            match random.next_u32() % 8 {
                0 => {
                    let found = bitmap.find(&memory, Some(&mut bits));
                    assert_eq!(found.is_some(), !model.is_empty());
                    assert!(found.is_none_or(|found| model.contains(&found)));
                    let first = bitmap.find(&memory, None);
                    assert_eq!(first.as_ref(), model.first());
                }
                1 => {
                    let count = 1 << (offset % 8);
                    let start = offset - offset % count;
                    let range = start..start + count;
                    let is_set = range.clone().all(|bit| model.contains(&bit));
                    assert_eq!(bitmap.clear_range(&memory, start, count), is_set);
                    if is_set {
                        model.retain(|bit| !range.contains(bit));
                    }
                }
                2..6 if is_filling => {
                    if model.insert(offset) {
                        bitmap.set(&memory, offset);
                    }
                }
                _ => {
                    if let Some(&next) = model.range(offset..).next() {
                        model.remove(&next);
                        bitmap.clear(&memory, next);
                    }
                }
            }
            assert_eq!(bitmap.count(), model.len());
        }
        while let Some(offset) = bitmap.find(&memory, Some(&mut bits)) {
            assert!(model.remove(&offset));
            bitmap.clear(&memory, offset);
        }
        assert!(model.is_empty());
    }
}
