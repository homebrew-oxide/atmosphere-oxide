// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::cell::UnsafeCell;
use core::fmt;
use core::marker::PhantomData;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicU32, Ordering::*};

use super::preemption;

/// The state of the lock. Writers get their turn in the order in which they came, and they keep new
/// readers out while they wait.
#[derive(Clone, Copy)]
#[doc(alias = "InternalReaderWriterBusyMutexValue")]
struct State {
    readers: u16,
    /// The number of the writer that has its turn.
    current_writer: u8,
    /// The number that the next writer gets.
    next_writer: u8,
}

impl State {
    fn from_raw(raw: u32) -> Self {
        let [low, high, current_writer, next_writer] = raw.to_le_bytes();
        Self {
            readers: u16::from_le_bytes([low, high]),
            current_writer,
            next_writer,
        }
    }

    fn raw(self) -> u32 {
        let [low, high] = self.readers.to_le_bytes();
        u32::from_le_bytes([low, high, self.current_writer, self.next_writer])
    }

    fn is_write_locked(self) -> bool {
        self.current_writer != self.next_writer
    }
}

/// A [`BusyMutex`](super::BusyMutex) that lets several threads read at once.
#[derive(Default)]
#[doc(alias = "ReaderWriterBusyMutexType")]
pub struct RwBusyMutex<T: ?Sized> {
    state: AtomicU32,
    data: UnsafeCell<T>,
}

// SAFETY: The lock gives either one thread full access to the data or several threads shared access.
unsafe impl<T: ?Sized + Send + Sync> Sync for RwBusyMutex<T> {}

impl<T> RwBusyMutex<T> {
    pub const fn new(data: T) -> Self {
        Self {
            state: AtomicU32::new(0),
            data: UnsafeCell::new(data),
        }
    }
}

impl<T: ?Sized> RwBusyMutex<T> {
    /// Waits until no thread writes or wants to write.
    #[doc(alias = "AcquireReadLockBusyMutex")]
    pub fn read(&self) -> RwBusyMutexReadGuard<'_, T> {
        loop {
            preemption::disable();
            let result = self.state.try_update(Acquire, Relaxed, |raw| {
                let state = State::from_raw(raw);
                assert!(state.readers < u16::MAX, "too many readers");
                (!state.is_write_locked()).then_some(raw + 1)
            });
            let Err(seen) = result else {
                return RwBusyMutexReadGuard {
                    mutex: self,
                    not_send: PhantomData,
                };
            };
            preemption::enable();
            preemption::relax(&self.state, seen);
        }
    }

    /// Waits until no thread reads and all writers that came earlier are done.
    #[doc(alias = "AcquireWriteLockBusyMutex")]
    pub fn write(&self) -> RwBusyMutexWriteGuard<'_, T> {
        preemption::disable();
        let before = self.state.update(AcqRel, Acquire, |raw| {
            let state = State::from_raw(raw);
            let next_writer = state.next_writer.wrapping_add(1);
            assert!(next_writer != state.current_writer, "too many writers");
            State {
                next_writer,
                ..state
            }
            .raw()
        });
        let own_number = State::from_raw(before).next_writer;
        loop {
            let raw = self.state.load(Acquire);
            let state = State::from_raw(raw);
            if state.readers == 0 && state.current_writer == own_number {
                return RwBusyMutexWriteGuard {
                    mutex: self,
                    not_send: PhantomData,
                };
            }
            preemption::relax(&self.state, raw);
        }
    }
}

impl<T: ?Sized> fmt::Debug for RwBusyMutex<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RwBusyMutex").finish_non_exhaustive()
    }
}

/// Shared access to the data of an [`RwBusyMutex`]. Unlocks on drop.
#[must_use = "the lock is released at once"]
#[doc(alias = "ReleaseReadLockBusyMutex")]
pub struct RwBusyMutexReadGuard<'a, T: ?Sized> {
    mutex: &'a RwBusyMutex<T>,
    /// Preemption is off for the thread that locked.
    not_send: PhantomData<*const ()>,
}

impl<T: ?Sized> Deref for RwBusyMutexReadGuard<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        // SAFETY: Nobody writes while the guard exists.
        unsafe { &*self.mutex.data.get() }
    }
}

impl<T: ?Sized> Drop for RwBusyMutexReadGuard<'_, T> {
    fn drop(&mut self) {
        self.mutex.state.fetch_sub(1, Release);
        preemption::enable();
    }
}

impl<T: ?Sized + fmt::Debug> fmt::Debug for RwBusyMutexReadGuard<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        (**self).fmt(f)
    }
}

/// Full access to the data of an [`RwBusyMutex`]. Unlocks on drop.
#[must_use = "the lock is released at once"]
#[doc(alias = "ReleaseWriteLockBusyMutex")]
pub struct RwBusyMutexWriteGuard<'a, T: ?Sized> {
    mutex: &'a RwBusyMutex<T>,
    /// Preemption is off for the thread that locked.
    not_send: PhantomData<*const ()>,
}

impl<T: ?Sized> Deref for RwBusyMutexWriteGuard<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        // SAFETY: Only the current thread has access while the guard exists.
        unsafe { &*self.mutex.data.get() }
    }
}

impl<T: ?Sized> DerefMut for RwBusyMutexWriteGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: Only the current thread has access while the guard exists.
        unsafe { &mut *self.mutex.data.get() }
    }
}

impl<T: ?Sized> Drop for RwBusyMutexWriteGuard<'_, T> {
    fn drop(&mut self) {
        self.mutex.state.update(Release, Relaxed, |raw| {
            let state = State::from_raw(raw);
            let current_writer = state.current_writer.wrapping_add(1);
            State {
                current_writer,
                ..state
            }
            .raw()
        });
        preemption::enable();
    }
}

impl<T: ?Sized + fmt::Debug> fmt::Debug for RwBusyMutexWriteGuard<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        (**self).fmt(f)
    }
}
