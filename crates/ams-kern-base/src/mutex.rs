// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Locks that contain what they protect.

use core::cell::UnsafeCell;
use core::fmt;
use core::marker::PhantomData;
use core::ops::{Deref, DerefMut};

use ams_kern_arch::cpu::{self, InterruptGuard};
use ams_kern_core::scheduler::{LightLock, ParkKey, Timeout, Waiting};

use crate::sched::{self, DispatchGuard, TicketLock};
use crate::thread;

/// A lock for a few instructions. Threads that wait for it keep their core busy.
#[derive(Default)]
#[doc(alias = "KSpinLock")]
pub struct SpinMutex<T: ?Sized> {
    lock: TicketLock,
    value: UnsafeCell<T>,
}

/// Like [`SpinMutex`], but interrupt handlers can use it too.
#[derive(Default)]
#[doc(alias = "KNotAlignedSpinLock")]
pub struct InterruptMutex<T: ?Sized>(SpinMutex<T>);

impl Default for TicketLock {
    fn default() -> Self {
        Self::new()
    }
}

// SAFETY: Only the thread that has the lock accesses the value.
unsafe impl<T: ?Sized + Send> Sync for SpinMutex<T> {}

impl<T> SpinMutex<T> {
    pub const fn new(value: T) -> Self {
        Self {
            lock: TicketLock::new(),
            value: UnsafeCell::new(value),
        }
    }
}

impl<T: ?Sized> SpinMutex<T> {
    pub fn lock(&self) -> SpinMutexGuard<'_, T, DispatchGuard> {
        let protection = sched::disable_dispatch();
        self.lock.lock();
        SpinMutexGuard {
            mutex: self,
            _protection: protection,
        }
    }

    /// Needs no lock, because nobody else has access.
    pub fn get_mut(&mut self) -> &mut T {
        self.value.get_mut()
    }
}

impl<T> InterruptMutex<T> {
    pub const fn new(value: T) -> Self {
        Self(SpinMutex::new(value))
    }
}

impl<T: ?Sized> InterruptMutex<T> {
    pub fn lock(&self) -> SpinMutexGuard<'_, T, InterruptGuard> {
        let protection = cpu::disable_interrupts();
        self.0.lock.lock();
        SpinMutexGuard {
            mutex: &self.0,
            _protection: protection,
        }
    }

    /// Needs no lock, because nobody else has access.
    pub fn get_mut(&mut self) -> &mut T {
        self.0.get_mut()
    }
}

/// Access to the value in a [`SpinMutex`] or [`InterruptMutex`].
#[must_use = "the lock is released when this is dropped"]
pub struct SpinMutexGuard<'a, T: ?Sized, P> {
    mutex: &'a SpinMutex<T>,
    /// What keeps the owner on the core. It is dropped after the lock.
    _protection: P,
}

impl<T: ?Sized, P> Deref for SpinMutexGuard<'_, T, P> {
    type Target = T;

    fn deref(&self) -> &T {
        // SAFETY: The current thread has the lock, and this is its only guard.
        unsafe { &*self.mutex.value.get() }
    }
}

impl<T: ?Sized, P> DerefMut for SpinMutexGuard<'_, T, P> {
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: As above, and the guard is borrowed mutably.
        unsafe { &mut *self.mutex.value.get() }
    }
}

impl<T: ?Sized, P> Drop for SpinMutexGuard<'_, T, P> {
    fn drop(&mut self) {
        self.mutex.lock.unlock();
    }
}

/// A lock whose waiters sleep, and lend their priority to the owner.
///
/// The value stays available after an error, because the kernel never continues
/// after one.
#[derive(Default)]
#[doc(alias = "KLightLock")]
pub struct LightMutex<T: ?Sized> {
    lock: LightLock,
    value: UnsafeCell<T>,
}

// SAFETY: Only the thread that has the lock accesses the value.
unsafe impl<T: ?Sized + Send> Sync for LightMutex<T> {}

impl<T> LightMutex<T> {
    pub const fn new(value: T) -> Self {
        Self {
            lock: LightLock::new(),
            value: UnsafeCell::new(value),
        }
    }
}

impl<T: ?Sized> LightMutex<T> {
    /// Takes the lock. The thread can sleep, so it must not have a lock of
    /// another kind.
    pub fn lock(&self) -> LightMutexGuard<'_, T> {
        let current = thread::current().key();
        debug_assert!(
            !self.lock.is_locked_by(current),
            "the lock is not recursive"
        );
        while let Err(seen) = self.lock.try_lock(current) {
            let parked = sched::lock().wait_light_lock(&self.lock, seen);
            if parked == Waiting::Parked {
                // The last owner has given the lock to this thread.
                debug_assert!(self.lock.is_locked_by(current));
                break;
            }
        }
        LightMutexGuard {
            mutex: self,
            not_send: PhantomData,
        }
    }

    #[doc(alias = "IsLockedByCurrentThread")]
    pub fn is_locked_by_current_thread(&self) -> bool {
        self.lock.is_locked_by(thread::current().key())
    }

    /// Needs no lock, because nobody else has access.
    pub fn get_mut(&mut self) -> &mut T {
        self.value.get_mut()
    }
}

/// Access to the value in a [`LightMutex`].
#[doc(alias = "KScopedLightLock")]
#[must_use = "the lock is released when this is dropped"]
pub struct LightMutexGuard<'a, T: ?Sized> {
    mutex: &'a LightMutex<T>,
    not_send: PhantomData<*const ()>,
}

// SAFETY: A shared guard only gives shared access to the value.
unsafe impl<T: ?Sized + Sync> Sync for LightMutexGuard<'_, T> {}

impl<T: ?Sized> Deref for LightMutexGuard<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        // SAFETY: The current thread has the lock, and this is its only guard.
        unsafe { &*self.mutex.value.get() }
    }
}

impl<T: ?Sized> DerefMut for LightMutexGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: As above, and the guard is borrowed mutably.
        unsafe { &mut *self.mutex.value.get() }
    }
}

impl<T: ?Sized> Drop for LightMutexGuard<'_, T> {
    fn drop(&mut self) {
        let lock = &self.mutex.lock;
        if !lock.try_unlock(thread::current().key()) && !cpu::is_panicking() {
            sched::lock().release_light_lock(lock);
        }
    }
}

/// A place where the owners of a [`LightMutex`] wait for a change of the value.
#[derive(Debug, Default)]
#[doc(alias = "KLightConditionVariable")]
pub struct LightCondvar {
    /// Keeps two of them from having the same address.
    _place: u8,
}

impl LightCondvar {
    pub const fn new() -> Self {
        Self { _place: 0 }
    }

    /// Releases the lock, waits for [`LightCondvar::notify_all`] or the end of
    /// the time, and takes the lock again.
    ///
    /// Unless `survives_termination` is set, the wait also ends when the thread
    /// has to terminate. Then this returns at once if it already has to.
    #[doc(alias = "Wait")]
    pub fn wait<'a, T: ?Sized>(
        &self,
        guard: LightMutexGuard<'a, T>,
        timeout: Timeout,
        survives_termination: bool,
    ) -> LightMutexGuard<'a, T> {
        let mutex = guard.mutex;
        let current = thread::current();
        {
            let mut scheduler = sched::lock();
            if !survives_termination && current.status().is_termination_requested() {
                return guard;
            }
            core::mem::forget(guard);
            if !mutex.lock.try_unlock(current.key()) {
                scheduler.release_light_lock(&mutex.lock);
            }
            // It cannot fail, because the thread does not have to terminate. The
            // caller sees from the value how the wait ended.
            let _ = scheduler.park(ParkKey::of(self), timeout, survives_termination);
        }
        mutex.lock()
    }

    /// Wakes all threads that wait here.
    #[doc(alias = "Broadcast")]
    pub fn notify_all(&self) {
        sched::lock().unpark_all(ParkKey::of(self), Ok(()));
    }
}

impl<T: ?Sized> fmt::Debug for SpinMutex<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SpinMutex(..)")
    }
}

impl<T: ?Sized> fmt::Debug for InterruptMutex<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("InterruptMutex(..)")
    }
}

impl<T: ?Sized> fmt::Debug for LightMutex<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LightMutex")
            .field("is_locked", &self.lock.is_locked())
            .finish_non_exhaustive()
    }
}

impl<T: ?Sized + fmt::Debug, P> fmt::Debug for SpinMutexGuard<'_, T, P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        (**self).fmt(f)
    }
}

impl<T: ?Sized + fmt::Debug> fmt::Debug for LightMutexGuard<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        (**self).fmt(f)
    }
}
