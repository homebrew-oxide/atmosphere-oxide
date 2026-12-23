// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

mod private {
    pub trait Sealed {}
}

/// An unsigned integer that can back a [`BitSet`].
pub trait Word: private::Sealed + Copy + Eq {
    const BITS: usize;
    const ZERO: Self;

    /// Returns the mask of the bit at `index`, counted from the top.
    fn bit_from_top(index: usize) -> Self;
    /// Returns the mask of every bit below the one at `index` from the top.
    fn below(index: usize) -> Self;
    fn leading_zeros(self) -> usize;
    fn and(self, other: Self) -> Self;
    fn or(self, other: Self) -> Self;
    fn not(self) -> Self;
}

macro_rules! word {
    ($($int:ty)*) => {$(
        impl private::Sealed for $int {}

        impl Word for $int {
            const BITS: usize = <$int>::BITS as usize;
            const ZERO: Self = 0;

            fn bit_from_top(index: usize) -> Self {
                1 << (Self::BITS as u32 - 1 - index as u32)
            }

            fn below(index: usize) -> Self {
                Self::bit_from_top(index) - 1
            }

            fn leading_zeros(self) -> usize {
                <$int>::leading_zeros(self) as usize
            }

            fn and(self, other: Self) -> Self {
                self & other
            }

            fn or(self, other: Self) -> Self {
                self | other
            }

            fn not(self) -> Self {
                !self
            }
        }
    )*};
}

word!(u8 u16 u32 u64);

/// A set of small integers that finds its smallest member quickly.
///
/// Bit 0 is the highest bit of the first word, so a scan is a count of leading
/// zeros.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
#[doc(alias = "BitSet8")]
#[doc(alias = "BitSet16")]
#[doc(alias = "BitSet32")]
#[doc(alias = "BitSet64")]
pub struct BitSet<const WORDS: usize, W: Word = u64>([W; WORDS]);

impl<const WORDS: usize, W: Word> BitSet<WORDS, W> {
    /// The number of bits, which is also what a scan returns if it finds none.
    pub const BITS: usize = WORDS * W::BITS;

    pub const fn new() -> Self {
        Self([W::ZERO; WORDS])
    }

    #[doc(alias = "SetBit")]
    pub fn insert(&mut self, bit: usize) {
        let word = &mut self.0[bit / W::BITS];
        *word = word.or(W::bit_from_top(bit % W::BITS));
    }

    #[doc(alias = "ClearBit")]
    pub fn remove(&mut self, bit: usize) {
        let word = &mut self.0[bit / W::BITS];
        *word = word.and(W::bit_from_top(bit % W::BITS).not());
    }

    pub fn contains(&self, bit: usize) -> bool {
        self.0[bit / W::BITS].and(W::bit_from_top(bit % W::BITS)) != W::ZERO
    }

    /// Returns the smallest member, or [`Self::BITS`] if the set is empty.
    #[doc(alias = "CountLeadingZero")]
    pub fn first(&self) -> usize {
        self.scan(0)
    }

    /// Returns the smallest member above `bit`, or [`Self::BITS`].
    #[doc(alias = "GetNextSet")]
    pub fn next_after(&self, bit: usize) -> usize {
        let index = bit / W::BITS;
        let Some(word) = self.0.get(index) else {
            return Self::BITS;
        };
        let rest = word.and(W::below(bit % W::BITS));
        if rest != W::ZERO {
            index * W::BITS + rest.leading_zeros()
        } else {
            self.scan(index + 1)
        }
    }

    fn scan(&self, start: usize) -> usize {
        (start..WORDS)
            .find(|&i| self.0[i] != W::ZERO)
            .map_or(Self::BITS, |i| i * W::BITS + self.0[i].leading_zeros())
    }
}

impl<const WORDS: usize, W: Word> Default for BitSet<WORDS, W> {
    fn default() -> Self {
        Self::new()
    }
}
