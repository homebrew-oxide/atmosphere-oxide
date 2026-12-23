// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) 2019 m4xw <m4x@m4xw.net>
// Copyright (c) 2019 Atmosphere-NX

//! Global values that threads of the file system process share.

use core::cell::{OnceCell, UnsafeCell};
use core::fmt;
use core::sync::atomic::{AtomicBool, Ordering};

/// A value that is set while there is only one thread.
pub struct StartupCell<T>(OnceCell<T>);

// SAFETY: `set` is the only function that changes the cell, and its caller
// promises that nobody else uses the cell meanwhile. After that all threads
// only share references to the value.
unsafe impl<T: Send + Sync> Sync for StartupCell<T> {}

impl<T> StartupCell<T> {
    pub const fn new() -> Self {
        Self(OnceCell::new())
    }

    /// # Safety
    ///
    /// No other thread may use the cell at the same time.
    pub unsafe fn set(&self, value: T) -> &T {
        self.0.get_or_init(|| value)
    }

    /// # Panics
    ///
    /// Panics if there is no value.
    pub fn get(&self) -> &T {
        self.0.get().expect("the value is set at the start")
    }
}

impl<T> fmt::Debug for StartupCell<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StartupCell").finish_non_exhaustive()
    }
}

/// A value for one user at a time.
///
/// It does not wait. The mutexes of the file system process do that, and this
/// makes sure that they really kept others out.
pub struct Exclusive<T> {
    is_used: AtomicBool,
    value: UnsafeCell<T>,
}

// SAFETY: `is_used` makes sure that only one thread at a time has access.
unsafe impl<T: Send> Sync for Exclusive<T> {}

impl<T> Exclusive<T> {
    pub const fn new(value: T) -> Self {
        Self {
            is_used: AtomicBool::new(false),
            value: UnsafeCell::new(value),
        }
    }

    /// # Panics
    ///
    /// Panics if the value is already in use.
    pub fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        struct Reset<'a>(&'a AtomicBool);

        impl Drop for Reset<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }

        let was_used = self.is_used.swap(true, Ordering::Acquire);
        assert!(!was_used, "the value is already in use");
        let _reset = Reset(&self.is_used);
        // SAFETY: Only the caller that changed the flag gets here, and it
        // changes back when the reference is gone.
        f(unsafe { &mut *self.value.get() })
    }

    /// Returns the value forever, or `None` if it is in use.
    #[expect(clippy::mut_from_ref, reason = "the flag allows only one reference")]
    pub fn take(&'static self) -> Option<&'static mut T> {
        // SAFETY: As for `with`, but the flag never changes back.
        (!self.is_used.swap(true, Ordering::Acquire)).then(|| unsafe { &mut *self.value.get() })
    }
}

impl<T> fmt::Debug for Exclusive<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Exclusive").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use super::*;

    #[test]
    fn one_user_at_a_time() {
        let value = Exclusive::new(1);
        value.with(|number| {
            *number += 1;
            let nested = catch_unwind(AssertUnwindSafe(|| value.with(|number| *number = 5)));
            assert!(nested.is_err());
        });
        assert_eq!(value.with(|number| *number), 2);
    }

    #[test]
    fn values_can_be_taken_once() {
        static VALUE: Exclusive<[u8; 4]> = Exclusive::new([1; 4]);
        assert_eq!(VALUE.with(|value| value[0]), 1);
        assert_eq!(VALUE.take(), Some(&mut [1; 4]));
        assert_eq!(VALUE.take(), None);
    }

    #[test]
    fn startup_value_is_kept() {
        let cell = StartupCell::new();
        // SAFETY: There are no other threads.
        assert_eq!(unsafe { cell.set(3) }, &3);
        assert_eq!(cell.get(), &3);
    }
}
