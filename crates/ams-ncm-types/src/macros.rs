// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

/// Declares integers with named values that travel in messages.
///
/// Unlike an enumeration, such a type can hold values without a name, which other programs may send.
///
/// ```
/// ams_ncm_types::open_enums! {
///     /// Where something is.
///     pub struct Place(u8) {
///         HERE = 0,
///         THERE = 1,
///     }
/// }
///
/// assert_eq!(format!("{:?} {:?}", Place::THERE, Place(9)), "THERE Place(0x9)");
/// ```
#[macro_export]
macro_rules! open_enums {
    ($(
        $(#[$meta:meta])*
        $visibility:vis struct $name:ident($type:ty) {
            $($(#[$value_meta:meta])* $value:ident = $number:expr,)+
        }
    )+) => {$(
        $(#[$meta])*
        #[derive(
            Clone,
            Copy,
            Default,
            PartialEq,
            Eq,
            PartialOrd,
            Ord,
            Hash,
            $crate::__private::bytemuck::Pod,
            $crate::__private::bytemuck::Zeroable,
        )]
        #[bytemuck(crate = "::ams_ncm_types::__private::bytemuck")]
        #[repr(transparent)]
        $visibility struct $name(pub $type);

        impl $name {
            $($(#[$value_meta])* pub const $value: Self = Self($number);)+
        }

        impl ::core::fmt::Debug for $name {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                match *self {
                    $(Self::$value => f.write_str(stringify!($value)),)+
                    Self(value) => write!(f, concat!(stringify!($name), "({:#x})"), value),
                }
            }
        }

        $crate::__private::values!($name);
    )+};
}
