// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::cell::UnsafeCell;
use core::fmt;
use core::marker::PhantomData;
use core::ops::{Deref, DerefMut};

use ams_svc::Handle;
use ams_svc_user::current_thread_handle;

use super::critical_section::Condition;
use super::mutex::Mutex;

#[derive(Debug, Default)]
struct State {
    readers: u32,
    waiting_readers: u32,
    waiting_writers: u32,
    writer: Handle,
}

impl State {
    /// A writer that waits keeps new readers out, or it could wait forever.
    fn can_read(&self) -> bool {
        self.writer == Handle::INVALID && self.waiting_writers == 0
    }

    fn can_write(&self) -> bool {
        self.writer == Handle::INVALID && self.readers == 0
    }
}

/// A lock that lets either several threads read or one thread write.
///
/// Unlike upstream's lock, the owner cannot lock it again for writing, because two exclusive
/// references to the data must not exist. A thread that reads must not read again either, because it
/// waits forever if another thread asked to write in between.
#[derive(Default)]
#[doc(alias = "ReaderWriterLockType")]
pub struct RwLock<T: ?Sized> {
    state: Mutex<State>,
    can_read: Condition,
    can_write: Condition,
    data: UnsafeCell<T>,
}

// SAFETY: The lock gives either one thread full access to the data or several threads shared access.
unsafe impl<T: ?Sized + Send + Sync> Sync for RwLock<T> {}

impl<T> RwLock<T> {
    #[doc(alias = "InitializeReaderWriterLock")]
    pub const fn new(data: T) -> Self {
        Self {
            state: Mutex::new(State {
                readers: 0,
                waiting_readers: 0,
                waiting_writers: 0,
                writer: Handle::INVALID,
            }),
            can_read: Condition::new(),
            can_write: Condition::new(),
            data: UnsafeCell::new(data),
        }
    }
}

impl<T: ?Sized> RwLock<T> {
    /// Waits until no thread writes or wants to write.
    ///
    /// # Panics
    ///
    /// Panics if the current thread writes.
    #[doc(alias = "AcquireReadLock")]
    pub fn read(&self) -> RwLockReadGuard<'_, T> {
        self.assert_not_writing();
        let mut state = self.state.lock();
        while !state.can_read() {
            state.waiting_readers += 1;
            state.wait(&self.can_read);
            state.waiting_readers -= 1;
        }
        state.readers += 1;
        self.read_guard()
    }

    /// Takes the lock for reading if no thread writes or wants to write.
    #[doc(alias = "TryAcquireReadLock")]
    pub fn try_read(&self) -> Option<RwLockReadGuard<'_, T>> {
        let mut state = self.state.lock();
        if !state.can_read() {
            return None;
        }
        state.readers += 1;
        Some(self.read_guard())
    }

    /// Waits until no thread reads or writes.
    ///
    /// # Panics
    ///
    /// Panics if the current thread writes.
    #[doc(alias = "AcquireWriteLock")]
    pub fn write(&self) -> RwLockWriteGuard<'_, T> {
        self.assert_not_writing();
        let mut state = self.state.lock();
        while !state.can_write() {
            state.waiting_writers += 1;
            state.wait(&self.can_write);
            state.waiting_writers -= 1;
        }
        state.writer = current_thread_handle();
        self.write_guard()
    }

    /// Takes the lock for writing if no thread reads or writes.
    #[doc(alias = "TryAcquireWriteLock")]
    pub fn try_write(&self) -> Option<RwLockWriteGuard<'_, T>> {
        let mut state = self.state.lock();
        if !state.can_write() {
            return None;
        }
        state.writer = current_thread_handle();
        Some(self.write_guard())
    }

    #[doc(alias("IsWriteLockHeldByCurrentThread", "IsReaderWriterLockOwnerThread"))]
    pub fn is_write_locked_by_current_thread(&self) -> bool {
        self.state.lock().writer == current_thread_handle()
    }

    #[doc(alias = "IsReadLockHeld")]
    pub fn is_read_locked(&self) -> bool {
        self.state.lock().readers != 0
    }

    fn assert_not_writing(&self) {
        assert!(!self.is_write_locked_by_current_thread(), "locked twice");
    }

    fn read_guard(&self) -> RwLockReadGuard<'_, T> {
        RwLockReadGuard {
            lock: self,
            not_send: PhantomData,
        }
    }

    fn write_guard(&self) -> RwLockWriteGuard<'_, T> {
        RwLockWriteGuard {
            lock: self,
            not_send: PhantomData,
        }
    }
}

impl<T: ?Sized> fmt::Debug for RwLock<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RwLock").finish_non_exhaustive()
    }
}

/// Shared access to the data of an [`RwLock`]. Unlocks on drop.
#[must_use = "the lock is released at once"]
#[doc(alias = "ReleaseReadLock")]
pub struct RwLockReadGuard<'a, T: ?Sized> {
    lock: &'a RwLock<T>,
    not_send: PhantomData<*const ()>,
}

impl<T: ?Sized> Deref for RwLockReadGuard<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        // SAFETY: Nobody writes while the guard exists.
        unsafe { &*self.lock.data.get() }
    }
}

impl<T: ?Sized> Drop for RwLockReadGuard<'_, T> {
    fn drop(&mut self) {
        let mut state = self.lock.state.lock();
        state.readers -= 1;
        if state.readers == 0 && state.waiting_writers > 0 {
            self.lock.can_write.notify_one();
        }
    }
}

impl<T: ?Sized + fmt::Debug> fmt::Debug for RwLockReadGuard<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        (**self).fmt(f)
    }
}

/// Full access to the data of an [`RwLock`]. Unlocks on drop.
#[must_use = "the lock is released at once"]
#[doc(alias = "ReleaseWriteLock")]
pub struct RwLockWriteGuard<'a, T: ?Sized> {
    lock: &'a RwLock<T>,
    not_send: PhantomData<*const ()>,
}

impl<T: ?Sized> Deref for RwLockWriteGuard<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        // SAFETY: Only the current thread has access while the guard exists.
        unsafe { &*self.lock.data.get() }
    }
}

impl<T: ?Sized> DerefMut for RwLockWriteGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: Only the current thread has access while the guard exists.
        unsafe { &mut *self.lock.data.get() }
    }
}

impl<T: ?Sized> Drop for RwLockWriteGuard<'_, T> {
    fn drop(&mut self) {
        let mut state = self.lock.state.lock();
        state.writer = Handle::INVALID;
        if state.waiting_writers > 0 {
            self.lock.can_write.notify_one();
        } else if state.waiting_readers > 0 {
            self.lock.can_read.notify_all();
        }
    }
}

impl<T: ?Sized + fmt::Debug> fmt::Debug for RwLockWriteGuard<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        (**self).fmt(f)
    }
}
