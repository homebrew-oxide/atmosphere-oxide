// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;
use core::num::NonZeroU32;

use crate::Result;

const MODULE_BITS: u32 = 9;
const DESCRIPTION_BITS: u32 = 13;
const RESERVED_BITS: u32 = 10;
const CODE_BITS: u32 = MODULE_BITS + DESCRIPTION_BITS;
const CODE_MASK: u32 = (1 << CODE_BITS) - 1;

const _: () = assert!(CODE_BITS + RESERVED_BITS == u32::BITS);

/// The module part of an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Module(u16);

impl Module {
    /// Creates a module number.
    ///
    /// # Panics
    ///
    /// Panics if `number` does not fit in 9 bits.
    pub const fn new(number: u16) -> Self {
        assert!(number < 1 << MODULE_BITS, "invalid module");
        Self(number)
    }

    pub const fn number(self) -> u16 {
        self.0
    }

    /// Creates the error of this module with the given description.
    ///
    /// # Panics
    ///
    /// Panics if `description` does not fit in 13 bits, or if the resulting
    /// code would be the success code.
    pub const fn error(self, description: u16) -> Error {
        assert!(description < 1 << DESCRIPTION_BITS, "invalid description");
        let code = self.0 as u32 | (description as u32) << MODULE_BITS;
        Error(NonZeroU32::new(code).expect("zero is the success code"))
    }

    /// Creates the inclusive range of errors from `first` to `last`.
    ///
    /// # Panics
    ///
    /// Panics if the range is empty or a description does not fit in 13 bits.
    pub const fn range(self, first: u16, last: u16) -> ErrorRange {
        assert!(first <= last, "empty range");
        ErrorRange {
            first: self.error(first),
            last: self.error(last),
        }
    }
}

/// A failure code.
///
/// Equality covers the reserved bits as well, which can hold extra context for
/// the error applet. Match on [`Error::code`] when the origin of an error is
/// not known.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
#[doc(alias = "Result")]
pub struct Error(NonZeroU32);

impl Error {
    /// Interprets a raw code, with zero as success.
    pub const fn check(raw: u32) -> Result {
        match NonZeroU32::new(raw) {
            Some(raw) => Err(Self(raw)),
            None => Ok(()),
        }
    }

    /// Returns the raw code of `result`, with zero for success.
    pub const fn raw_result(result: Result) -> u32 {
        match result {
            Ok(()) => 0,
            Err(error) => error.raw(),
        }
    }

    pub const fn from_raw(raw: NonZeroU32) -> Self {
        Self(raw)
    }

    /// Returns the raw code including the reserved bits.
    #[doc(alias = "GetValue")]
    pub const fn raw(self) -> u32 {
        self.0.get()
    }

    /// Returns this error without the reserved bits.
    ///
    /// An error with nothing but reserved bits is returned unchanged, because
    /// the masked code would mean success.
    #[doc(alias = "GetInnerValue")]
    pub const fn code(self) -> Self {
        match NonZeroU32::new(self.raw() & CODE_MASK) {
            Some(code) => Self(code),
            None => self,
        }
    }

    #[doc(alias = "GetModule")]
    pub const fn module(self) -> Module {
        Module((self.raw() & ((1 << MODULE_BITS) - 1)) as u16)
    }

    #[doc(alias = "GetDescription")]
    pub const fn description(self) -> u16 {
        ((self.raw() & CODE_MASK) >> MODULE_BITS) as u16
    }

    #[doc(alias = "GetReserved")]
    pub const fn reserved(self) -> u16 {
        (self.raw() >> CODE_BITS) as u16
    }

    /// Replaces the reserved bits. Bits of `reserved` above the tenth are lost.
    #[doc(alias = "MergeReserved")]
    pub const fn with_reserved(self, reserved: u16) -> Self {
        let raw = (self.raw() & CODE_MASK) | (reserved as u32) << CODE_BITS;
        match NonZeroU32::new(raw) {
            Some(raw) => Self(raw),
            None => self,
        }
    }

    /// Returns the name of this error if this crate defines it.
    ///
    /// This pulls in the names of every module.
    #[doc(alias = "GetResultName")]
    pub const fn name(self) -> Option<ErrorName> {
        crate::modules::name_of(self.module(), self.description())
    }
}

/// Formats the error the way the system shows it, such as `2002-0001`.
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "2{:03}-{:04}", self.module().0, self.description())
    }
}

impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Error({self}, {:#010x})", self.raw())
    }
}

impl core::error::Error for Error {}

/// An inclusive range of errors that is not an error itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ErrorRange {
    first: Error,
    last: Error,
}

impl ErrorRange {
    /// Returns whether `error` is in the range. Ignores the reserved bits.
    ///
    /// This compares whole codes like the system does. The module is the low
    /// part of a code, so an error of another module whose description lies
    /// strictly inside of the range is accepted too. Compare
    /// [`Error::module`] first where that matters.
    #[doc(alias = "Includes")]
    pub const fn contains(self, error: Error) -> bool {
        let code = error.raw() & CODE_MASK;
        self.first.raw() <= code && code <= self.last.raw()
    }

    pub const fn module(self) -> Module {
        self.first.module()
    }

    pub const fn first_description(self) -> u16 {
        self.first.description()
    }

    pub const fn last_description(self) -> u16 {
        self.last.description()
    }
}

/// A range of errors whose first code is an error of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RangedError(ErrorRange);

impl RangedError {
    pub const fn new(range: ErrorRange) -> Self {
        Self(range)
    }

    pub const fn error(self) -> Error {
        self.0.first
    }

    pub const fn range(self) -> ErrorRange {
        self.0
    }

    /// Returns whether `error` is in the range. Ignores the reserved bits.
    #[doc(alias = "Includes")]
    pub const fn contains(self, error: Error) -> bool {
        self.0.contains(error)
    }
}

impl From<RangedError> for Error {
    fn from(ranged: RangedError) -> Self {
        ranged.error()
    }
}

/// The name of an error.
///
/// `Display` prints the upstream spelling, such as `PathNotFound`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ErrorName(&'static str);

impl ErrorName {
    #[doc(hidden)]
    pub const fn new(constant: &'static str) -> Self {
        Self(constant)
    }

    /// Returns the name of the constant, such as `PATH_NOT_FOUND`.
    pub const fn constant(self) -> &'static str {
        self.0
    }
}

impl fmt::Display for ErrorName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use fmt::Write;

        let mut after_digit = false;
        self.0.split('_').try_for_each(|word| {
            // `TO_1_8V` is `To1_8V`, everything else drops the underscores.
            if after_digit && word.starts_with(|c: char| c.is_ascii_digit()) {
                f.write_char('_')?;
            }
            after_digit = word.ends_with(|c: char| c.is_ascii_digit());

            let mut after_letter = false;
            word.chars().try_for_each(|c| {
                let c = if after_letter {
                    c.to_ascii_lowercase()
                } else {
                    c
                };
                after_letter |= c.is_ascii_alphabetic();
                f.write_char(c)
            })
        })
    }
}
