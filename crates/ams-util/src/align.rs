// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Alignment and overlap of addresses.
//!
//! Alignments must be powers of two. Results wrap at the end of the address
//! space, unlike `next_multiple_of`.

macro_rules! align {
    ($int:ty, $up:ident, $down:ident, $is:ident) => {
        /// Rounds up to a multiple of `alignment`, a power of two.
        #[doc(alias = "AlignUp")]
        pub const fn $up(value: $int, alignment: $int) -> $int {
            value.wrapping_add(alignment - 1) & !(alignment - 1)
        }

        /// Rounds down to a multiple of `alignment`, a power of two.
        #[doc(alias = "AlignDown")]
        pub const fn $down(value: $int, alignment: $int) -> $int {
            value & !(alignment - 1)
        }

        /// Returns whether `value` is a multiple of `alignment`, a power of two.
        #[doc(alias = "IsAligned")]
        pub const fn $is(value: $int, alignment: $int) -> bool {
            value & (alignment - 1) == 0
        }
    };
}

align!(usize, align_up, align_down, is_aligned);
align!(u64, align_up_u64, align_down_u64, is_aligned_u64);
align!(u32, align_up_u32, align_down_u32, is_aligned_u32);

/// Returns whether two regions given as address and size share an address.
#[doc(alias = "HasOverlap")]
pub const fn has_overlap(address0: u64, size0: u64, address1: u64, size1: u64) -> bool {
    if address0 <= address1 {
        address1 < address0.wrapping_add(size0)
    } else {
        address0 < address1.wrapping_add(size1)
    }
}

/// Returns whether the region at `address` contains `pointer`.
#[doc(alias = "Contains")]
pub const fn contains(address: u64, size: u64, pointer: u64) -> bool {
    address <= pointer && pointer < address.wrapping_add(size)
}
