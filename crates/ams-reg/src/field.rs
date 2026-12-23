// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;
use core::marker::PhantomData;
use core::ops::BitOr;

use crate::{Block, RegisterValue};

/// A type for the content of a [`Field`].
pub trait FieldType: Copy {
    /// The number of bits that `from_bits` looks at.
    const WIDTH: u32;

    fn from_bits(bits: u32) -> Self;
    fn into_bits(self) -> u32;
}

impl FieldType for u32 {
    const WIDTH: u32 = u32::BITS;

    fn from_bits(bits: u32) -> Self {
        bits
    }

    fn into_bits(self) -> u32 {
        self
    }
}

impl FieldType for bool {
    const WIDTH: u32 = 1;

    fn from_bits(bits: u32) -> Self {
        bits & 1 != 0
    }

    fn into_bits(self) -> u32 {
        self.into()
    }
}

/// A range of bits in the registers of block `B` that holds a `V`.
#[derive(Clone, Copy, PartialEq, Eq)]
#[doc(alias = "BitsMask")]
pub struct Field<B, V = u32> {
    offset: u32,
    width: u32,
    marker: PhantomData<fn() -> (B, V)>,
}

impl<B: Block, V: FieldType> Field<B, V> {
    /// # Panics
    ///
    /// Panics if the field is empty, leaves a 32-bit register or is wider than
    /// its type.
    #[doc(alias = "REG_BITS_MASK")]
    pub const fn new(offset: u32, width: u32) -> Self {
        assert!(width > 0 && width <= V::WIDTH, "bad field width");
        assert!(offset < u32::BITS && width <= u32::BITS - offset);
        Self {
            offset,
            width,
            marker: PhantomData,
        }
    }

    #[doc(alias = "GetOffset")]
    pub const fn offset(self) -> u32 {
        self.offset
    }

    #[doc(alias = "GetWidth")]
    pub const fn width(self) -> u32 {
        self.width
    }

    /// Returns the bits of the register that belong to the field.
    #[doc(alias = "EncodeMask")]
    pub const fn mask(self) -> u32 {
        (u32::MAX >> (u32::BITS - self.width)) << self.offset
    }

    /// Returns the field with `value` in it. Bits that do not fit are lost.
    #[doc(alias = "REG_BITS_VALUE")]
    #[doc(alias = "REG_BITS_VALUE_FROM_MASK")]
    pub fn value(self, value: V) -> FieldSet<B> {
        self.raw_value(value.into_bits())
    }

    /// Does what [`Field::value`] does, but in constants too.
    pub const fn raw_value(self, value: u32) -> FieldSet<B> {
        FieldSet::new(self.mask(), value << self.offset)
    }

    /// Takes the field out of the value of a register.
    #[doc(alias = "GetField")]
    pub fn get<T: RegisterValue>(self, register: T) -> V {
        V::from_bits((register.low_u32() & self.mask()) >> self.offset)
    }

    /// Replaces the field in the value of a register.
    #[doc(alias = "SetField")]
    pub fn set<T: RegisterValue>(self, register: &mut T, value: V) {
        *register = self.value(value).apply_to(*register);
    }
}

impl<B: Block, V: FieldType> fmt::Debug for Field<B, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Field")
            .field("offset", &self.offset)
            .field("width", &self.width)
            .finish()
    }
}

/// New content for one or more fields of a register. Combine them with `|`.
#[derive(Clone, Copy, PartialEq, Eq)]
#[doc(alias = "BitsValue")]
pub struct FieldSet<B> {
    mask: u32,
    bits: u32,
    marker: PhantomData<fn() -> B>,
}

impl<B: Block> FieldSet<B> {
    /// Creates a set from the bits it covers and their content.
    pub const fn new(mask: u32, bits: u32) -> Self {
        Self {
            mask,
            bits: bits & mask,
            marker: PhantomData,
        }
    }

    /// Returns the bits that belong to one of the fields.
    #[doc(alias = "EncodeMask")]
    pub const fn mask(self) -> u32 {
        self.mask
    }

    /// Returns the content of the fields, with all other bits clear.
    #[doc(alias = "Encode")]
    #[doc(alias = "EncodeValue")]
    pub const fn bits(self) -> u32 {
        self.bits
    }

    /// Does what `|` does, but in constants too.
    #[must_use]
    pub const fn or(self, other: Self) -> Self {
        Self::new(self.mask | other.mask, self.bits | other.bits)
    }

    /// Replaces the fields in the value of a register.
    pub fn apply_to<T: RegisterValue>(self, register: T) -> T {
        (register & !T::from_u32(self.mask)) | T::from_u32(self.bits)
    }

    /// Returns true if all fields in the value of a register are the same.
    pub fn matches<T: RegisterValue>(self, register: T) -> bool {
        register & T::from_u32(self.mask) == T::from_u32(self.bits)
    }
}

impl<B: Block> BitOr for FieldSet<B> {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        self.or(other)
    }
}

impl<B: Block> fmt::Debug for FieldSet<B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FieldSet({:#010x} of {:#010x})", self.bits, self.mask)
    }
}

/// Declares [`Field`] constants for a block.
///
/// Each line has the offset and the width. The width can be left out if a type
/// from [`values!`](crate::values) is given.
#[macro_export]
#[doc(alias = "REG_DEFINE_NAMED_REG")]
macro_rules! fields {
    ($block:ty: $($(#[$meta:meta])* $name:ident $(: $type:ty)? = $offset:expr $(, $width:expr)?;)*) => {
        $(
            $(#[$meta])*
            pub const $name: $crate::Field<$block $(, $type)?> =
                $crate::fields!(@new $offset $(, $width)? $(; $type)?);
        )*
    };
    (@new $offset:expr, $width:expr $(; $type:ty)?) => { $crate::Field::new($offset, $width) };
    (@new $offset:expr; $type:ty) => {
        $crate::Field::new($offset, <$type as $crate::FieldType>::WIDTH)
    };
}

/// Declares enums for the content of fields.
///
/// The variants count up from zero and there must be one for every value.
#[macro_export]
#[doc(alias = "REG_DEFINE_NAMED_BIT_ENUM")]
#[doc(alias = "REG_DEFINE_NAMED_TWO_BIT_ENUM")]
#[doc(alias = "REG_DEFINE_NAMED_THREE_BIT_ENUM")]
#[doc(alias = "REG_DEFINE_NAMED_FOUR_BIT_ENUM")]
macro_rules! values {
    ($($(#[$meta:meta])* $vis:vis enum $name:ident { $($variant:ident),+ $(,)? })+) => {$(
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        $vis enum $name { $($variant),+ }

        impl $crate::FieldType for $name {
            const WIDTH: u32 = {
                let count = [$(Self::$variant),+].len();
                assert!(count.is_power_of_two(), "a value has no variant");
                count.ilog2()
            };

            fn from_bits(bits: u32) -> Self {
                const VALUES: &[$name] = &[$($name::$variant),+];
                VALUES[bits as usize % VALUES.len()]
            }

            fn into_bits(self) -> u32 {
                self as u32
            }
        }
    )+};
}
