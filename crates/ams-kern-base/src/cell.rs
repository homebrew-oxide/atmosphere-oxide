// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Values outside of the scheduler that its lock protects.

use core::cell::UnsafeCell;
use core::fmt;
use core::marker::PhantomData;

/// The proof that the current thread holds the scheduler lock.
///
/// There is only one as long as the lock is held, see
/// [`SchedulerGuard::split`](crate::sched::SchedulerGuard::split).
#[derive(Debug)]
pub struct Token(PhantomData<*const ()>);

impl Token {
    pub(crate) const fn new() -> Self {
        Self(PhantomData)
    }
}

/// A value that is only accessible with the scheduler lock.
#[derive(Default)]
pub struct SchedulerCell<T>(UnsafeCell<T>);

// SAFETY: The token exists once, on the thread that has the lock. So accesses
// from different threads are never at the same time, and the lock orders them.
unsafe impl<T: Send> Sync for SchedulerCell<T> {}

impl<T> SchedulerCell<T> {
    pub const fn new(value: T) -> Self {
        Self(UnsafeCell::new(value))
    }

    pub fn borrow<'a>(&'a self, _token: &'a Token) -> &'a T {
        // SAFETY: A mutable reference borrows the only token mutably, so there is
        // none.
        unsafe { &*self.0.get() }
    }

    /// Only one value can be borrowed mutably at a time.
    pub fn borrow_mut<'a>(&'a self, _token: &'a mut Token) -> &'a mut T {
        // SAFETY: Every other reference borrows the only token, so there is none.
        unsafe { &mut *self.0.get() }
    }

    /// Needs no lock, because nobody else has access.
    pub fn get_mut(&mut self) -> &mut T {
        self.0.get_mut()
    }
}

impl<T> fmt::Debug for SchedulerCell<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SchedulerCell(..)")
    }
}
