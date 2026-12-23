// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

/// Defines the errors of a module as constants in the current scope.
///
/// - `NAME = 1;` defines an [`Error`](crate::Error).
/// - `NAME = 1..=9;` defines a [`RangedError`](crate::RangedError).
/// - `NAME in 1..=9;` defines an [`ErrorRange`](crate::ErrorRange), for groups
///   that upstream calls abstract.
///
/// It also defines the constant `MODULE` and the function `name_of`.
///
/// ```
/// mod example {
///     ams_results::define_results! {
///         module 444;
///
///         TIMEOUT in 100..=199;
///             READ_TIMEOUT = 110..=119;
///                 HEADER_READ_TIMEOUT = 111;
///     }
/// }
///
/// assert!(example::TIMEOUT.contains(example::HEADER_READ_TIMEOUT));
/// assert_eq!(example::READ_TIMEOUT.error().description(), 110);
/// ```
#[macro_export]
#[doc(alias = "R_DEFINE_NAMESPACE_RESULT_MODULE")]
#[doc(alias = "R_DEFINE_ERROR_RESULT")]
#[doc(alias = "R_DEFINE_ERROR_RANGE")]
#[doc(alias = "R_DEFINE_ABSTRACT_ERROR_RANGE")]
macro_rules! define_results {
    (
        module $module:literal;
        $( $(#[$meta:meta])* $name:ident $kind:tt $first:literal $(..= $last:literal)?; )*
    ) => {
        /// The module that every error in this scope belongs to.
        pub const MODULE: $crate::Module = $crate::Module::new($module);

        $( $crate::__define_result!($(#[$meta])* $name $kind $first $(..= $last)?); )*

        /// Returns the name of the error with the given description.
        pub const fn name_of(description: u16) -> ::core::option::Option<$crate::ErrorName> {
            // A single error wins over a range that starts with the same code.
            match description {
                $( $first if $crate::__result_is!(single $kind $($last)?) => {
                    return Some($crate::ErrorName::new(stringify!($name)));
                } )*
                _ => {}
            }
            match description {
                $( $first if $crate::__result_is!(concrete $kind) => {
                    Some($crate::ErrorName::new(stringify!($name)))
                } )*
                _ => None,
            }
        }
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __define_result {
    ($(#[$meta:meta])* $name:ident = $description:literal) => {
        $(#[$meta])*
        pub const $name: $crate::Error = MODULE.error($description);
    };
    ($(#[$meta:meta])* $name:ident = $first:literal ..= $last:literal) => {
        $(#[$meta])*
        pub const $name: $crate::RangedError =
            $crate::RangedError::new(MODULE.range($first, $last));
    };
    ($(#[$meta:meta])* $name:ident in $first:literal ..= $last:literal) => {
        $(#[$meta])*
        pub const $name: $crate::ErrorRange = MODULE.range($first, $last);
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __result_is {
    (single = ) => {
        true
    };
    (single $kind:tt $last:literal) => {
        false
    };
    (concrete =) => {
        true
    };
    (concrete in) => {
        false
    };
}
