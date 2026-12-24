// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::cell::UnsafeCell;

/// A variable for the programs of the boot processor, which have one thread and
/// no interrupts.
pub struct Variable<T>(UnsafeCell<T>);

// SAFETY: There is only one thread.
unsafe impl<T> Sync for Variable<T> {}

impl<T> Variable<T> {
    pub const fn new(value: T) -> Self {
        Self(UnsafeCell::new(value))
    }

    /// # Safety
    ///
    /// Nothing may use an earlier reference to the value any more.
    #[expect(clippy::mut_from_ref, reason = "the caller makes sure of that")]
    pub unsafe fn get(&self) -> &mut T {
        // SAFETY: The caller promises that this is the only reference.
        unsafe { &mut *self.0.get() }
    }
}
