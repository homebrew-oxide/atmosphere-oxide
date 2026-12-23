// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_results::Result;
use ams_svc::Handle;

/// A kernel handle that closes on drop.
#[derive(Debug, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct OwnedHandle(Handle);

impl OwnedHandle {
    /// Takes ownership of a handle.
    ///
    /// # Safety
    ///
    /// The handle must be open, and nothing else may close it.
    pub const unsafe fn from_raw(handle: Handle) -> Self {
        Self(handle)
    }

    pub const fn raw(&self) -> Handle {
        self.0
    }

    /// Gives up ownership without closing the handle.
    #[must_use = "the handle leaks"]
    pub const fn into_raw(self) -> Handle {
        let handle = self.0;
        core::mem::forget(self);
        handle
    }

    /// Closes the handle and reports the result, which a drop ignores.
    pub fn close(self) -> Result {
        // SAFETY: This value was the only owner.
        unsafe { crate::close_handle(self.into_raw()) }
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: This value is the only owner. A handle that cannot be closed
        // is already gone.
        let _ = unsafe { crate::close_handle(self.0) };
    }
}
