// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;
use core::marker::PhantomData;
use core::ops::{BitAnd, BitOr, Not};

use crate::{Field, FieldSet, FieldType};

/// A group of registers in one mapping. Use [`registers!`](crate::registers)
/// to declare one.
pub trait Block: Copy {
    /// The size of the group in bytes.
    const SIZE: usize;
}

mod sealed {
    pub trait Sealed {}
}

/// The integers that a register can hold.
pub trait RegisterValue:
    sealed::Sealed
    + Copy
    + PartialEq
    + BitAnd<Output = Self>
    + BitOr<Output = Self>
    + Not<Output = Self>
    + fmt::Debug
{
    /// Converts `value` and drops the bits that do not fit.
    fn from_u32(value: u32) -> Self;

    /// Returns the low 32 bits.
    fn low_u32(self) -> u32;
}

macro_rules! impl_register_value {
    ($($type:ty)*) => {$(
        impl sealed::Sealed for $type {}

        impl RegisterValue for $type {
            fn from_u32(value: u32) -> Self {
                value as $type
            }

            fn low_u32(self) -> u32 {
                self as u32
            }
        }
    )*};
}

impl_register_value!(u8 u16 u32 u64);

/// A register of block `B` with the width of `T`.
///
/// The offset is inside the block and aligned for `T`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Register<B, T = u32> {
    offset: usize,
    marker: PhantomData<fn() -> (B, T)>,
}

impl<B: Block, T: RegisterValue> Register<B, T> {
    /// # Panics
    ///
    /// Panics if the register is not aligned or not completely in the block.
    pub const fn new(offset: usize) -> Self {
        assert!(
            offset < B::SIZE && size_of::<T>() <= B::SIZE - offset,
            "register outside of its block"
        );
        assert!(
            offset.is_multiple_of(size_of::<T>()),
            "register not aligned"
        );
        Self {
            offset,
            marker: PhantomData,
        }
    }

    /// Returns the distance in bytes from the start of the block.
    pub const fn offset(self) -> usize {
        self.offset
    }

    /// Returns the register `bytes` after this one.
    ///
    /// # Panics
    ///
    /// Panics if that register is not aligned or not completely in the block.
    #[must_use]
    pub const fn add(self, bytes: usize) -> Self {
        assert!(bytes < B::SIZE);
        Self::new(self.offset + bytes)
    }
}

impl<B, T> fmt::Debug for Register<B, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Register({:#x})", self.offset)
    }
}

/// Access to the registers of a block.
pub trait Registers<B: Block> {
    #[doc(alias = "Read")]
    fn read<T: RegisterValue>(&self, register: Register<B, T>) -> T;

    #[doc(alias = "Write")]
    fn write<T: RegisterValue>(&self, register: Register<B, T>, value: T);

    /// Reads one field.
    #[doc(alias = "GetValue")]
    fn get<T: RegisterValue, V: FieldType>(
        &self,
        register: Register<B, T>,
        field: Field<B, V>,
    ) -> V {
        field.get(self.read(register))
    }

    /// Returns true if all given fields have the given content.
    #[doc(alias = "HasValue")]
    fn has<T: RegisterValue>(&self, register: Register<B, T>, fields: FieldSet<B>) -> bool {
        fields.matches(self.read(register))
    }

    /// Writes the given fields and clears all other bits.
    #[doc(alias = "Write")]
    fn write_fields<T: RegisterValue>(&self, register: Register<B, T>, fields: FieldSet<B>) {
        self.write(register, T::from_u32(fields.bits()));
    }

    /// Changes the given fields and keeps all other bits.
    #[doc(alias = "ReadWrite")]
    fn modify<T: RegisterValue>(&self, register: Register<B, T>, fields: FieldSet<B>) {
        self.write(register, fields.apply_to(self.read(register)));
    }

    /// Sets the bits that are in `mask`.
    #[doc(alias = "SetBits")]
    fn set_bits<T: RegisterValue>(&self, register: Register<B, T>, mask: T) {
        self.write(register, self.read(register) | mask);
    }

    /// Clears the bits that are in `mask`.
    #[doc(alias = "ClearBits")]
    fn clear_bits<T: RegisterValue>(&self, register: Register<B, T>, mask: T) {
        self.write(register, self.read(register) & !mask);
    }

    /// Clears the bits that are not in `mask`.
    #[doc(alias = "MaskBits")]
    fn mask_bits<T: RegisterValue>(&self, register: Register<B, T>, mask: T) {
        self.write(register, self.read(register) & mask);
    }
}

impl<B: Block, R: Registers<B> + ?Sized> Registers<B> for &R {
    fn read<T: RegisterValue>(&self, register: Register<B, T>) -> T {
        (**self).read(register)
    }

    fn write<T: RegisterValue>(&self, register: Register<B, T>, value: T) {
        (**self).write(register, value);
    }
}

/// Declares a [`Block`] with its size and [`Register`] constants for it.
///
/// Registers have 32 bits unless a type is given.
#[macro_export]
macro_rules! registers {
    (
        $(#[$meta:meta])*
        $vis:vis block $block:ident: $size:expr;
        $($(#[$register_meta:meta])* $name:ident $(: $type:ty)? = $offset:expr;)*
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        $vis enum $block {}

        impl $crate::Block for $block {
            const SIZE: usize = $size;
        }

        $(
            $(#[$register_meta])*
            pub const $name: $crate::Register<$block $(, $type)?> = $crate::Register::new($offset);
        )*
    };
}
