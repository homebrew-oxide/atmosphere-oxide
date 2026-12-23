// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::cell::UnsafeCell;
use core::fmt;
use core::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// Zeroed memory that is part of the program and gets one owner, for example a heap.
///
/// It is aligned to 16 bytes.
#[repr(C, align(16))]
pub struct StaticMemory<const SIZE: usize> {
    memory: UnsafeCell<[u8; SIZE]>,
    is_taken: AtomicBool,
}

// SAFETY: Only the first call to `take` gets a reference to the memory.
unsafe impl<const SIZE: usize> Sync for StaticMemory<SIZE> {}

impl<const SIZE: usize> StaticMemory<SIZE> {
    pub const fn new() -> Self {
        Self {
            memory: UnsafeCell::new([0; SIZE]),
            is_taken: AtomicBool::new(false),
        }
    }

    /// Hands out the memory.
    ///
    /// # Panics
    ///
    /// Panics if somebody has it already.
    #[track_caller]
    #[allow(clippy::mut_from_ref, reason = "it only works once")]
    pub fn take(&'static self) -> &'static mut [u8] {
        assert!(
            !self.is_taken.swap(true, Relaxed),
            "the memory has an owner"
        );
        // SAFETY: This happens once, so the reference is the only one.
        unsafe { &mut *self.memory.get() }
    }
}

impl<const SIZE: usize> Default for StaticMemory<SIZE> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const SIZE: usize> fmt::Debug for StaticMemory<SIZE> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StaticMemory")
            .field("size", &SIZE)
            .field("is_taken", &self.is_taken)
            .finish_non_exhaustive()
    }
}
