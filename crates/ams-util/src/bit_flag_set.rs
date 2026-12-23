// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign, BitXor, BitXorAssign, Not};

/// A set of `BITS` flags in `WORDS` words, with flag 0 in the lowest bit.
///
/// The layout is the one of the word array. Use [`u64`] words for more than 32
/// flags to match upstream.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct BitFlagSet<const BITS: usize, const WORDS: usize, W = u64>([W; WORDS]);

macro_rules! bit_flag_set {
    ($word:ty) => {
        impl<const BITS: usize, const WORDS: usize> BitFlagSet<BITS, WORDS, $word> {
            const WORD_BITS: usize = <$word>::BITS as usize;

            const LAST_WORD: $word = {
                assert!(BITS > 0 && WORDS == BITS.div_ceil(Self::WORD_BITS), "wrong word count");
                <$word>::MAX >> (WORDS * Self::WORD_BITS - BITS)
            };

            pub const EMPTY: Self = Self([0; WORDS]);

            pub const ALL: Self = {
                let mut words = [<$word>::MAX; WORDS];
                words[WORDS - 1] = Self::LAST_WORD;
                Self(words)
            };

            /// Creates a set from its words. Bits past the last flag are cleared.
            pub const fn from_words(mut words: [$word; WORDS]) -> Self {
                words[WORDS - 1] &= Self::LAST_WORD;
                Self(words)
            }

            pub const fn words(&self) -> &[$word; WORDS] {
                &self.0
            }

            /// Returns whether a flag is set.
            ///
            /// # Panics
            ///
            /// This and the other methods that take an index panic if it is
            /// not below `BITS`.
            pub const fn test(&self, index: usize) -> bool {
                assert!(index < BITS);
                self.0[index / Self::WORD_BITS] >> (index % Self::WORD_BITS) & 1 != 0
            }

            pub const fn set(&mut self, index: usize, on: bool) {
                assert!(index < BITS);
                let mask = 1 << (index % Self::WORD_BITS);
                if on {
                    self.0[index / Self::WORD_BITS] |= mask;
                } else {
                    self.0[index / Self::WORD_BITS] &= !mask;
                }
            }

            /// Returns the set with one more flag, for use in constants.
            #[must_use]
            pub const fn with(mut self, index: usize) -> Self {
                self.set(index, true);
                self
            }

            pub const fn toggle(&mut self, index: usize) {
                self.set(index, !self.test(index));
            }

            #[doc(alias = "PopCount")]
            pub fn count(&self) -> usize {
                self.0.iter().map(|word| word.count_ones() as usize).sum()
            }

            #[doc(alias = "IsAnySet")]
            pub fn any(&self) -> bool {
                self.0.iter().any(|&word| word != 0)
            }

            #[doc(alias = "IsAllSet")]
            pub fn all(&self) -> bool {
                *self == Self::ALL
            }

            #[doc(alias = "IsAllOff")]
            pub fn none(&self) -> bool {
                !self.any()
            }
        }

        impl<const BITS: usize, const WORDS: usize> Default for BitFlagSet<BITS, WORDS, $word> {
            fn default() -> Self {
                Self::EMPTY
            }
        }

        impl<const BITS: usize, const WORDS: usize> Not for BitFlagSet<BITS, WORDS, $word> {
            type Output = Self;

            fn not(self) -> Self {
                Self::from_words(self.0.map(|word| !word))
            }
        }

        bit_flag_set!($word, BitAnd bitand, BitAndAssign bitand_assign);
        bit_flag_set!($word, BitOr bitor, BitOrAssign bitor_assign);
        bit_flag_set!($word, BitXor bitxor, BitXorAssign bitxor_assign);
    };
    ($word:ty, $op:ident $method:ident, $assign_op:ident $assign:ident) => {
        impl<const BITS: usize, const WORDS: usize> $assign_op for BitFlagSet<BITS, WORDS, $word> {
            fn $assign(&mut self, other: Self) {
                for (word, other) in self.0.iter_mut().zip(other.0) {
                    word.$assign(other);
                }
            }
        }

        impl<const BITS: usize, const WORDS: usize> $op for BitFlagSet<BITS, WORDS, $word> {
            type Output = Self;

            fn $method(mut self, other: Self) -> Self {
                self.$assign(other);
                self
            }
        }
    };
}

bit_flag_set!(u32);
bit_flag_set!(u64);
