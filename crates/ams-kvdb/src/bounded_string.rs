// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt::{self, Write};
use core::hash::{Hash, Hasher};
use core::ops::Range;

/// A string without zeros in a buffer of `N` bytes, the last of which stays zero.
///
/// Methods panic when a string does not fit, as the strings of programs always do.
///
/// ```
/// use ams_kvdb::BoundedString;
///
/// let mut path = BoundedString::<16>::format(format_args!("{:02x}/", 0xAB));
/// path.push_str("name");
/// assert_eq!(path.as_bytes(), b"ab/name");
/// assert!(path.as_bytes().ends_with(b"name"));
/// assert_eq!(path.sub_string(3..5).to_string(), "na");
/// ```
#[derive(Clone, Copy)]
pub struct BoundedString<const N: usize> {
    buffer: [u8; N],
    length: usize,
}

impl<const N: usize> BoundedString<N> {
    pub const EMPTY: Self = {
        assert!(N > 0, "there is no room for the zero at the end");
        Self {
            buffer: [0; N],
            length: 0,
        }
    };

    /// Copies a string up to its first zero.
    ///
    /// # Panics
    ///
    /// Panics if the string does not fit.
    #[doc(alias = "Make")]
    pub fn new(text: &[u8]) -> Self {
        let mut string = Self::EMPTY;
        string.push(text);
        string
    }

    /// # Panics
    ///
    /// Panics if the string does not fit.
    #[doc(alias("MakeFormat", "AssignFormat"))]
    pub fn format(arguments: fmt::Arguments<'_>) -> Self {
        let mut string = Self::EMPTY;
        string.push_format(arguments);
        string
    }

    /// Adds a string up to its first zero.
    ///
    /// # Panics
    ///
    /// Panics if the string does not fit.
    #[doc(alias = "Append")]
    pub fn push(&mut self, text: &[u8]) {
        assert!(self.try_push(text), "the string is too long");
    }

    /// Like [`Self::push`] for text.
    pub fn push_str(&mut self, text: &str) {
        self.push(text.as_bytes());
    }

    /// # Panics
    ///
    /// Panics if the string does not fit.
    #[doc(alias = "AppendFormat")]
    pub fn push_format(&mut self, arguments: fmt::Arguments<'_>) {
        self.write_fmt(arguments).expect("the string is too long");
    }

    fn try_push(&mut self, text: &[u8]) -> bool {
        let text = text.split(|&byte| byte == 0).next().unwrap_or_default();
        let end = self.length + text.len();
        if end >= N {
            return false;
        }
        self.buffer[self.length..end].copy_from_slice(text);
        self.length = end;
        true
    }

    #[doc(alias = "GetLength")]
    pub const fn len(&self) -> usize {
        self.length
    }

    pub const fn is_empty(&self) -> bool {
        self.length == 0
    }

    /// Returns the string without the zero.
    pub fn as_bytes(&self) -> &[u8] {
        &self.buffer[..self.length]
    }

    /// Returns the string and zeros after it.
    #[doc(alias = "Get")]
    pub const fn as_buffer(&self) -> &[u8; N] {
        &self.buffer
    }

    /// Returns a part of the string.
    ///
    /// # Panics
    ///
    /// Panics if the string ends before the range.
    #[doc(alias("GetSubString", "MakeSubString"))]
    pub fn sub_string(&self, range: Range<usize>) -> Self {
        Self::new(&self.as_bytes()[range])
    }
}

/// Fails if the text does not fit.
impl<const N: usize> Write for BoundedString<N> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.try_push(text.as_bytes())
            .then_some(())
            .ok_or(fmt::Error)
    }
}

impl<const N: usize> Default for BoundedString<N> {
    fn default() -> Self {
        Self::EMPTY
    }
}

impl<const N: usize> PartialEq for BoundedString<N> {
    fn eq(&self, other: &Self) -> bool {
        self.as_bytes() == other.as_bytes()
    }
}

impl<const N: usize> Eq for BoundedString<N> {}

impl<const N: usize> Hash for BoundedString<N> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_bytes().hash(state);
    }
}

impl<const N: usize> fmt::Display for BoundedString<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.as_bytes().escape_ascii().fmt(f)
    }
}

impl<const N: usize> fmt::Debug for BoundedString<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "\"{self}\"")
    }
}
