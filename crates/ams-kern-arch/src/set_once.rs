// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::cell::UnsafeCell;
use core::fmt;
use core::mem::MaybeUninit;
use core::sync::atomic::AtomicU8;
use core::sync::atomic::Ordering::{Acquire, Relaxed, Release};

const EMPTY: u8 = 0;
const WRITING: u8 = 1;
const READY: u8 = 2;

/// A value that the kernel creates once while it starts.
pub struct SetOnce<T> {
    state: AtomicU8,
    value: UnsafeCell<MaybeUninit<T>>,
}

// SAFETY: The value is written by one thread before `state` is `READY`, and only
// shared afterwards.
unsafe impl<T: Send + Sync> Sync for SetOnce<T> {}

impl<T> SetOnce<T> {
    pub const fn new() -> Self {
        Self {
            state: AtomicU8::new(EMPTY),
            value: UnsafeCell::new(MaybeUninit::uninit()),
        }
    }

    /// # Panics
    ///
    /// Panics if there already is a value.
    pub fn set(&self, value: T) -> &T {
        let is_first = self
            .state
            .compare_exchange(EMPTY, WRITING, Relaxed, Relaxed)
            .is_ok();
        assert!(is_first, "the value is already set");
        // SAFETY: Only one thread gets here, and nobody reads the value yet.
        let value = unsafe { (*self.value.get()).write(value) };
        self.state.store(READY, Release);
        value
    }

    pub fn get(&self) -> Option<&T> {
        if self.state.load(Acquire) != READY {
            return None;
        }
        // SAFETY: The value was written before the state, and it never changes.
        let value = unsafe { &*self.value.get() };
        // SAFETY: As above.
        Some(unsafe { value.assume_init_ref() })
    }
}

impl<T> Default for SetOnce<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: fmt::Debug> fmt::Debug for SetOnce<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("SetOnce").field(&self.get()).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_set_once() {
        let value = SetOnce::new();
        assert_eq!(value.get(), None);
        assert_eq!(value.set(5), &5);
        assert_eq!(value.get(), Some(&5));
        let again = std::panic::catch_unwind(core::panic::AssertUnwindSafe(|| *value.set(6)));
        assert!(again.is_err());
        assert_eq!(value.get(), Some(&5));
    }
}
