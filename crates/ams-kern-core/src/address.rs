// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Addresses, with one type for each address space.

use core::fmt;
use core::ops::{Add, AddAssign, Sub, SubAssign};

use ams_util::align::{align_down_u64, align_up_u64, is_aligned_u64};

#[doc(alias = "PageSize")]
pub const PAGE_SIZE: usize = 0x1000;

macro_rules! addresses {
    ($($(#[$meta:meta])* $name:ident;)+) => {$(
        $(#[$meta])*
        #[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
        #[repr(transparent)]
        pub struct $name(u64);

        impl $name {
            pub const NULL: Self = Self(0);

            pub const fn new(address: u64) -> Self {
                Self(address)
            }

            #[doc(alias = "GetInteger")]
            pub const fn get(self) -> u64 {
                self.0
            }

            pub const fn is_null(self) -> bool {
                self.0 == 0
            }

            /// `alignment` must be a power of two.
            pub const fn is_aligned(self, alignment: usize) -> bool {
                is_aligned_u64(self.0, alignment as u64)
            }

            /// `alignment` must be a power of two.
            pub const fn align_down(self, alignment: usize) -> Self {
                Self(align_down_u64(self.0, alignment as u64))
            }

            /// `alignment` must be a power of two. The result can wrap to zero.
            pub const fn align_up(self, alignment: usize) -> Self {
                Self(align_up_u64(self.0, alignment as u64))
            }

            /// Returns the distance to the last multiple of a power of two.
            pub const fn offset_in(self, alignment: usize) -> usize {
                (self.0 & (alignment as u64 - 1)) as usize
            }

            pub const fn checked_add(self, size: usize) -> Option<Self> {
                match self.0.checked_add(size as u64) {
                    Some(address) => Some(Self(address)),
                    None => None,
                }
            }
        }

        /// The kernel also computes with addresses that a process has chosen, so
        /// this wraps. Use `checked_add` where that matters.
        impl Add<usize> for $name {
            type Output = Self;

            fn add(self, size: usize) -> Self {
                Self(self.0.wrapping_add(size as u64))
            }
        }

        impl AddAssign<usize> for $name {
            fn add_assign(&mut self, size: usize) {
                *self = *self + size;
            }
        }

        impl Sub<usize> for $name {
            type Output = Self;

            fn sub(self, size: usize) -> Self {
                Self(self.0.wrapping_sub(size as u64))
            }
        }

        impl SubAssign<usize> for $name {
            fn sub_assign(&mut self, size: usize) {
                *self = *self - size;
            }
        }

        /// The distance from a lower address.
        impl Sub for $name {
            type Output = usize;

            fn sub(self, base: Self) -> usize {
                self.0.wrapping_sub(base.0) as usize
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!(stringify!($name), "({:#x})"), self.0)
            }
        }
    )+};
}

addresses! {
    /// An address on the bus.
    #[doc(alias = "KPhysicalAddress")]
    PhysicalAddress;

    /// An address in the part of the address space that belongs to the kernel.
    #[doc(alias = "KVirtualAddress")]
    VirtualAddress;

    /// An address that a page table translates, usually one of a process.
    ///
    /// The kernel must not access memory through it, except with the functions
    /// that can handle a fault.
    #[doc(alias = "KProcessAddress")]
    ProcessAddress;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_align_and_wrap() {
        let address = ProcessAddress::new(0x12345);
        assert_eq!(address.align_down(PAGE_SIZE).get(), 0x12000);
        assert_eq!(address.align_up(PAGE_SIZE).get(), 0x13000);
        assert_eq!(address.offset_in(PAGE_SIZE), 0x345);
        assert!(!address.is_aligned(2) && address.align_down(2).is_aligned(2));
        assert_eq!(address + 5 - address, 5);
        let last = ProcessAddress::new(u64::MAX);
        assert_eq!(last + 1, ProcessAddress::NULL);
        assert_eq!(last.checked_add(1), None);
    }
}
