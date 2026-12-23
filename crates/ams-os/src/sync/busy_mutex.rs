// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::cell::UnsafeCell;
use core::fmt;
use core::marker::PhantomData;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicU32, Ordering::*};

use super::preemption;

/// A lock for work of a few instructions. Waiting threads keep their core busy, and the scheduler
/// does not preempt the owner.
///
/// Do not block and do not make supervisor calls while you hold it.
#[derive(Default)]
#[doc(alias = "BusyMutexType")]
pub struct BusyMutex<T: ?Sized> {
    is_locked: AtomicU32,
    data: UnsafeCell<T>,
}

// SAFETY: Only the owner of the lock reaches the data, so sharing the mutex moves the data between
// threads at most.
unsafe impl<T: ?Sized + Send> Sync for BusyMutex<T> {}

impl<T> BusyMutex<T> {
    pub const fn new(data: T) -> Self {
        Self {
            is_locked: AtomicU32::new(0),
            data: UnsafeCell::new(data),
        }
    }
}

impl<T: ?Sized> BusyMutex<T> {
    /// Waits for the lock and takes it. Never returns if the current thread owns it.
    #[doc(alias = "LockBusyMutex")]
    pub fn lock(&self) -> BusyMutexGuard<'_, T> {
        loop {
            if let Some(guard) = self.try_lock() {
                return guard;
            }
            preemption::relax(&self.is_locked, 1);
        }
    }

    /// Takes the lock if it is free.
    #[doc(alias = "TryLockBusyMutex")]
    pub fn try_lock(&self) -> Option<BusyMutexGuard<'_, T>> {
        preemption::disable();
        let result = self.is_locked.compare_exchange(0, 1, Acquire, Relaxed);
        if result.is_err() {
            preemption::enable();
            return None;
        }
        Some(BusyMutexGuard {
            mutex: self,
            not_send: PhantomData,
        })
    }
}

impl<T: ?Sized> fmt::Debug for BusyMutex<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BusyMutex").finish_non_exhaustive()
    }
}

/// Access to the data of a [`BusyMutex`]. Unlocks on drop.
#[must_use = "the lock is released at once"]
#[doc(alias = "UnlockBusyMutex")]
pub struct BusyMutexGuard<'a, T: ?Sized> {
    mutex: &'a BusyMutex<T>,
    /// Preemption is off for the thread that locked.
    not_send: PhantomData<*const ()>,
}

impl<T: ?Sized> Deref for BusyMutexGuard<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        // SAFETY: The current thread owns the lock while the guard exists.
        unsafe { &*self.mutex.data.get() }
    }
}

impl<T: ?Sized> DerefMut for BusyMutexGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: The current thread owns the lock while the guard exists.
        unsafe { &mut *self.mutex.data.get() }
    }
}

impl<T: ?Sized> Drop for BusyMutexGuard<'_, T> {
    fn drop(&mut self) {
        self.mutex.is_locked.store(0, Release);
        preemption::enable();
    }
}

impl<T: ?Sized + fmt::Debug> fmt::Debug for BusyMutexGuard<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        (**self).fmt(f)
    }
}
