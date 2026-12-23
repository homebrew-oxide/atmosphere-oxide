// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

/// Defines an integer newtype with bit fields.
///
/// Every field `name / with_name: index, count => type` gets a getter and a
/// setter that returns the changed value. All of them are `const`. The type is
/// `bool` or an integer. Bits that do not fit in the field are dropped.
///
/// ```
/// ams_util::bit_pack! {
///     /// The attributes of a page.
///     #[derive(PartialEq, Eq)]
///     pub struct Attributes(u32) {
///         pub is_user / with_user: 0, 1 => bool;
///         pub index / with_index: 1, 5 => u8;
///     }
/// }
///
/// const USER: Attributes = Attributes::new().with_user(true).with_index(9);
/// assert_eq!(USER.bits(), 0b1_0011);
/// assert_eq!(USER.index(), 9);
/// ```
#[macro_export]
#[doc(alias = "BitPack8")]
#[doc(alias = "BitPack16")]
#[doc(alias = "BitPack32")]
#[doc(alias = "BitPack64")]
macro_rules! bit_pack {
    (
        $(#[$meta:meta])*
        $vis:vis struct $name:ident($storage:ty) {
            $(
                $(#[$field_meta:meta])*
                $field_vis:vis $get:ident / $with:ident: $index:expr, $count:expr => $type:tt;
            )*
        }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy)]
        #[repr(transparent)]
        $vis struct $name($storage);

        #[allow(dead_code, clippy::int_plus_one)]
        impl $name {
            /// Creates a value with every bit clear.
            pub const fn new() -> Self {
                Self(0)
            }

            pub const fn from_bits(bits: $storage) -> Self {
                Self(bits)
            }

            pub const fn bits(self) -> $storage {
                self.0
            }

            $(
                $(#[$field_meta])*
                $field_vis const fn $get(self) -> $type {
                    const MASK: $storage = <$storage>::MAX >> (<$storage>::BITS - $count);
                    let value = (self.0 >> $index) & MASK;
                    $crate::__bit_pack_decode!(value, $type)
                }

                $(#[$field_meta])*
                #[must_use]
                $field_vis const fn $with(self, value: $type) -> Self {
                    const MASK: $storage = <$storage>::MAX >> (<$storage>::BITS - $count);
                    const { assert!($count <= <$storage>::BITS - $index, "field out of range") };
                    Self((self.0 & !(MASK << $index)) | ((value as $storage & MASK) << $index))
                }
            )*
        }

        impl ::core::default::Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl ::core::fmt::Debug for $name {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                f.debug_struct(stringify!($name))
                    $(.field(stringify!($get), &self.$get()))*
                    .finish()
            }
        }
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __bit_pack_decode {
    ($value:ident, bool) => {
        $value != 0
    };
    ($value:ident, $type:ty) => {
        $value as $type
    };
}
