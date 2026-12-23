// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use bytemuck::{Pod, Zeroable};

/// The most handles that one call takes.
pub const ARGUMENT_HANDLE_COUNT_MAX: i32 = 0x40;

/// The timeout for waiting without an end.
pub const WAIT_INFINITE: i64 = -1;

/// A reference to a kernel object.
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Pod, Zeroable)]
#[repr(transparent)]
pub struct Handle(pub u32);

impl Handle {
    #[doc(alias = "InvalidHandle")]
    pub const INVALID: Self = Self(0);

    #[doc(alias = "PseudoHandle")]
    pub const CURRENT_THREAD: Self = Self(0xFFFF_8000);
    #[doc(alias = "PseudoHandle")]
    pub const CURRENT_PROCESS: Self = Self(0xFFFF_8001);

    /// The bit that marks a locked mutex with waiters. It is not part of the
    /// handle.
    #[doc(alias = "HandleWaitMask")]
    pub const WAIT_MASK: u32 = 1 << 30;

    /// Returns true for the handles that mean the caller itself.
    #[doc(alias = "IsPseudoHandle")]
    pub const fn is_pseudo(self) -> bool {
        matches!(self, Self::CURRENT_THREAD | Self::CURRENT_PROCESS)
    }
}

impl fmt::Debug for Handle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Handle({:#x})", self.0)
    }
}
