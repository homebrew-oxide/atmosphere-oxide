// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;
use core::marker::PhantomData;

/// An address in the caller. It has the size of a pointer in the ABI of a call.
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct Address(pub usize);

/// A size in bytes. It has the size of a pointer in the ABI of a call.
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct Size(pub usize);

impl fmt::Debug for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Address({:#x})", self.0)
    }
}

impl fmt::Debug for Size {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Size({:#x})", self.0)
    }
}

macro_rules! user_pointers {
    ($($(#[$meta:meta])* $name:ident)+) => {$(
        $(#[$meta])*
        #[repr(transparent)]
        pub struct $name<T> {
            address: usize,
            marker: PhantomData<fn() -> T>,
        }

        impl<T> $name<T> {
            pub const fn new(address: usize) -> Self {
                Self {
                    address,
                    marker: PhantomData,
                }
            }

            /// Returns the address, which the caller can choose freely.
            #[doc(alias = "GetPointerUnsafe")]
            pub const fn address(self) -> usize {
                self.address
            }

            pub const fn is_null(self) -> bool {
                self.address == 0
            }
        }

        impl<T> Clone for $name<T> {
            fn clone(&self) -> Self {
                *self
            }
        }

        impl<T> Copy for $name<T> {}

        impl<T> Default for $name<T> {
            fn default() -> Self {
                Self::new(0)
            }
        }

        impl<T> fmt::Debug for $name<T> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!(stringify!($name), "({:#x})"), self.address)
            }
        }
    )+};
}

user_pointers! {
    /// A pointer to one or more `T` in the caller that a call reads.
    UserPointer

    /// A pointer to one or more `T` in the caller that a call writes.
    #[doc(alias = "UserPointer")]
    UserPointerMut
}
