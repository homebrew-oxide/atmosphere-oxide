// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::cell::UnsafeCell;
use core::fmt;
use core::marker::PhantomData;
use core::ops::{Deref, DerefMut};

use ams_util::TimeSpan;

use super::critical_section::{Condition, CriticalSection};
use crate::tick::Deadline;

/// A lock around data. It adds four bytes to the data and needs no setup, so it works in a `static`.
#[derive(Default)]
#[doc(alias = "SdkMutex")]
pub struct Mutex<T: ?Sized> {
    lock: CriticalSection,
    data: UnsafeCell<T>,
}

// SAFETY: Only the owner of the lock reaches the data, so sharing the mutex moves the data between
// threads at most.
unsafe impl<T: ?Sized + Send> Sync for Mutex<T> {}

impl<T> Mutex<T> {
    pub const fn new(data: T) -> Self {
        Self {
            lock: CriticalSection::new(),
            data: UnsafeCell::new(data),
        }
    }

    pub fn into_inner(self) -> T {
        self.data.into_inner()
    }
}

impl<T: ?Sized> Mutex<T> {
    /// Waits for the lock and takes it.
    ///
    /// # Panics
    ///
    /// Panics if the current thread owns it already.
    #[doc(alias = "LockSdkMutex")]
    pub fn lock(&self) -> MutexGuard<'_, T> {
        assert!(!self.is_locked_by_current_thread(), "locked twice");
        self.lock.lock();
        MutexGuard::new(self)
    }

    /// Takes the lock if it is free.
    ///
    /// # Panics
    ///
    /// Panics if the current thread owns it already.
    #[doc(alias = "TryLockSdkMutex")]
    pub fn try_lock(&self) -> Option<MutexGuard<'_, T>> {
        assert!(!self.is_locked_by_current_thread(), "locked twice");
        self.lock.try_lock().then(|| MutexGuard::new(self))
    }

    #[doc(alias = "IsSdkMutexLockedByCurrentThread")]
    pub fn is_locked_by_current_thread(&self) -> bool {
        self.lock.is_locked_by_current_thread()
    }

    pub fn get_mut(&mut self) -> &mut T {
        self.data.get_mut()
    }
}

impl<T: ?Sized + fmt::Debug> fmt::Debug for Mutex<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = f.debug_tuple("Mutex");
        if !self.is_locked_by_current_thread()
            && let Some(guard) = self.try_lock()
        {
            debug.field(&&*guard);
        }
        debug.finish_non_exhaustive()
    }
}

/// Access to the data of a [`Mutex`]. Unlocks on drop.
#[must_use = "the lock is released at once"]
#[doc(alias = "UnlockSdkMutex")]
pub struct MutexGuard<'a, T: ?Sized> {
    mutex: &'a Mutex<T>,
    /// Only the thread that locked may unlock.
    not_send: PhantomData<*const ()>,
}

// SAFETY: A shared guard only gives shared access to the data.
unsafe impl<T: ?Sized + Sync> Sync for MutexGuard<'_, T> {}

impl<'a, T: ?Sized> MutexGuard<'a, T> {
    fn new(mutex: &'a Mutex<T>) -> Self {
        Self {
            mutex,
            not_send: PhantomData,
        }
    }

    pub(crate) fn wait(&mut self, condition: &Condition) {
        condition.wait(&self.mutex.lock);
    }

    pub(crate) fn wait_until(&mut self, condition: &Condition, deadline: Deadline) -> bool {
        condition.wait_until(&self.mutex.lock, deadline)
    }

    /// Gives other threads a chance to take the lock.
    pub(crate) fn bump(&mut self) {
        self.mutex.lock.unlock();
        self.mutex.lock.lock();
    }
}

impl<T: ?Sized> Deref for MutexGuard<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        // SAFETY: The current thread owns the lock while the guard exists.
        unsafe { &*self.mutex.data.get() }
    }
}

impl<T: ?Sized> DerefMut for MutexGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: The current thread owns the lock while the guard exists.
        unsafe { &mut *self.mutex.data.get() }
    }
}

impl<T: ?Sized> Drop for MutexGuard<'_, T> {
    fn drop(&mut self) {
        self.mutex.lock.unlock();
    }
}

impl<T: ?Sized + fmt::Debug> fmt::Debug for MutexGuard<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        (**self).fmt(f)
    }
}

/// Whether a wait ended because of a signal or because the time was up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "ConditionVariableStatus")]
pub enum WaitStatus {
    Signaled,
    TimedOut,
}

/// Lets threads wait for a change of the data in a [`Mutex`].
///
/// A wait can end without a reason, so check the data in a loop or use [`Self::wait_while`].
#[derive(Debug, Default)]
#[doc(alias = "SdkConditionVariable")]
#[doc(alias = "ConditionVariableType")]
pub struct ConditionVariable(Condition);

impl ConditionVariable {
    pub const fn new() -> Self {
        Self(Condition::new())
    }

    /// Wakes the waiting thread with the highest priority.
    #[doc(alias = "SignalConditionVariable")]
    pub fn notify_one(&self) {
        self.0.notify_one();
    }

    /// Wakes all waiting threads.
    #[doc(alias = "BroadcastConditionVariable")]
    pub fn notify_all(&self) {
        self.0.notify_all();
    }

    /// Unlocks, waits for a signal and locks again.
    #[doc(alias = "WaitConditionVariable")]
    pub fn wait<T: ?Sized>(&self, guard: &mut MutexGuard<'_, T>) {
        guard.wait(&self.0);
    }

    /// Like [`Self::wait`] with an end. The guard has the lock again in both cases.
    #[doc(alias = "TimedWaitConditionVariable")]
    pub fn wait_timeout<T: ?Sized>(
        &self,
        guard: &mut MutexGuard<'_, T>,
        timeout: TimeSpan,
    ) -> WaitStatus {
        if timeout == TimeSpan::ZERO {
            guard.bump();
            return WaitStatus::TimedOut;
        }
        match guard.wait_until(&self.0, Deadline::after(timeout)) {
            true => WaitStatus::Signaled,
            false => WaitStatus::TimedOut,
        }
    }

    /// Waits as long as `condition` returns true.
    pub fn wait_while<T: ?Sized>(
        &self,
        guard: &mut MutexGuard<'_, T>,
        mut condition: impl FnMut(&mut T) -> bool,
    ) {
        while condition(guard) {
            self.wait(guard);
        }
    }
}
