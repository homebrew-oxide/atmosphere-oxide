// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::cell::Cell;
use core::fmt;
use core::marker::PhantomData;
use core::ops::Deref;

use super::critical_section::CriticalSection;

/// A lock that its owner can lock again. Because of that it only gives shared access to the data.
#[doc(alias = "SdkRecursiveMutex")]
#[doc(alias = "InitializeMutex")]
pub struct RecursiveMutex<T: ?Sized> {
    lock: CriticalSection,
    /// Belongs to the owner of the lock.
    count: Cell<u32>,
    data: T,
}

// SAFETY: Only the owner of the lock reaches the count and the data, so sharing the mutex moves
// them between threads at most.
unsafe impl<T: ?Sized + Send> Sync for RecursiveMutex<T> {}

impl<T> RecursiveMutex<T> {
    pub const fn new(data: T) -> Self {
        Self {
            lock: CriticalSection::new(),
            count: Cell::new(0),
            data,
        }
    }
}

impl<T: ?Sized> RecursiveMutex<T> {
    /// Waits for the lock and takes it. Returns at once if the current thread owns it.
    #[doc(alias = "LockSdkRecursiveMutex")]
    #[doc(alias = "LockMutex")]
    pub fn lock(&self) -> RecursiveMutexGuard<'_, T> {
        if !self.is_locked_by_current_thread() {
            self.lock.lock();
        }
        self.enter()
    }

    /// Takes the lock if it is free or belongs to the current thread.
    #[doc(alias = "TryLockSdkRecursiveMutex")]
    #[doc(alias = "TryLockMutex")]
    pub fn try_lock(&self) -> Option<RecursiveMutexGuard<'_, T>> {
        let is_owner = self.is_locked_by_current_thread() || self.lock.try_lock();
        is_owner.then(|| self.enter())
    }

    fn enter(&self) -> RecursiveMutexGuard<'_, T> {
        let count = self.count.get().checked_add(1);
        self.count.set(count.expect("locked too many times"));
        RecursiveMutexGuard {
            mutex: self,
            not_send: PhantomData,
        }
    }

    #[doc(alias = "IsSdkRecursiveMutexLockedByCurrentThread")]
    #[doc(alias = "IsMutexLockedByCurrentThread")]
    pub fn is_locked_by_current_thread(&self) -> bool {
        self.lock.is_locked_by_current_thread()
    }
}

impl<T: ?Sized> fmt::Debug for RecursiveMutex<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RecursiveMutex").finish_non_exhaustive()
    }
}

/// Access to the data of a [`RecursiveMutex`]. The last one unlocks on drop.
#[must_use = "the lock is released at once"]
#[doc(alias = "UnlockSdkRecursiveMutex")]
#[doc(alias = "UnlockMutex")]
pub struct RecursiveMutexGuard<'a, T: ?Sized> {
    mutex: &'a RecursiveMutex<T>,
    /// Only the thread that locked may unlock.
    not_send: PhantomData<*const ()>,
}

impl<T: ?Sized> Deref for RecursiveMutexGuard<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.mutex.data
    }
}

impl<T: ?Sized> Drop for RecursiveMutexGuard<'_, T> {
    fn drop(&mut self) {
        let count = self.mutex.count.get() - 1;
        self.mutex.count.set(count);
        if count == 0 {
            self.mutex.lock.unlock();
        }
    }
}

impl<T: ?Sized + fmt::Debug> fmt::Debug for RecursiveMutexGuard<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        (**self).fmt(f)
    }
}
