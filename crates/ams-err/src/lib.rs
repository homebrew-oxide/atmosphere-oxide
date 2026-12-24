// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What errors carry for the screen that shows them.
//!
//! An [`ErrorContext`] has the details of an error. A program registers it with the system and puts
//! its [`ContextDescriptor`] into the error, so that the one who shows the error can find it. The
//! text of an error, such as `2162-0002`, is the `Display` form of [`Error`].

#![no_std]
#![forbid(unsafe_code)]

mod context;

use ams_results::Error;
use bytemuck::{Pod, Zeroable};

pub use context::{ContextReaderClient, ErrorContexts, IContextReader, PulledContext};

/// The kind of details in an [`ErrorContext`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(transparent)]
pub struct ErrorContextType(pub u8);

impl ErrorContextType {
    pub const NONE: Self = Self(0);
    pub const HTTP: Self = Self(1);
    pub const FILE_SYSTEM: Self = Self(2);
    pub const WEB_MEDIA_PLAYER: Self = Self(3);
    pub const LOCAL_CONTENT_SHARE: Self = Self(4);
}

/// The details of an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct ErrorContext {
    pub kind: ErrorContextType,
    pub reserved: [u8; 7],
    /// The layout depends on the kind.
    pub data: [u8; 0x1F8],
}

const _: () = assert!(size_of::<ErrorContext>() == 0x200);

impl ErrorContext {
    pub const NONE: Self = Self {
        kind: ErrorContextType::NONE,
        reserved: [0; 7],
        data: [0; 0x1F8],
    };
}

/// The number of a registered [`ErrorContext`], from 1 to 0x1FF.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ContextDescriptor(u16);

impl ContextDescriptor {
    /// Marks the reserved bits of an error that have a descriptor.
    const FLAG: u16 = 0x200;

    /// Returns `None` if the number is out of range.
    pub const fn new(value: u16) -> Option<Self> {
        match value {
            1..=0x1FF => Some(Self(value)),
            _ => None,
        }
    }

    pub const fn value(self) -> u16 {
        self.0
    }

    /// Returns the descriptor in an error, if there is one.
    #[doc(alias = "GetContextDescriptorFromResult")]
    pub const fn of(error: Error) -> Option<Self> {
        match error.reserved() {
            reserved if reserved & Self::FLAG != 0 => Self::new(reserved & !Self::FLAG),
            _ => None,
        }
    }

    /// Returns the error with this descriptor in it.
    #[doc(alias = "MakeResultWithContextDescriptor")]
    pub const fn attach_to(self, error: Error) -> Error {
        error.with_reserved(self.0 | Self::FLAG)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ams_results::fs;

    #[test]
    fn errors_keep_their_descriptor() {
        for value in 1..=0x1FF {
            let descriptor = ContextDescriptor::new(value).unwrap();
            let error = descriptor.attach_to(fs::PATH_NOT_FOUND);
            assert_eq!(ContextDescriptor::of(error), Some(descriptor));
            assert_eq!(error.code(), fs::PATH_NOT_FOUND);
        }
    }

    #[test]
    fn other_errors_have_none() {
        assert_eq!(ContextDescriptor::new(0), None);
        assert_eq!(ContextDescriptor::new(0x200), None);
        for reserved in [0, 1, 0x1FF, 0x200] {
            let error = fs::PATH_NOT_FOUND.with_reserved(reserved);
            assert_eq!(ContextDescriptor::of(error), None);
        }
    }
}
