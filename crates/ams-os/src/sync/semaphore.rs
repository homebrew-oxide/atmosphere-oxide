// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use ams_util::TimeSpan;

use super::critical_section::Condition;
use super::light_event::LightEvent;
use super::mutex::Mutex;
use crate::ClearMode;
use crate::multi_wait::{MultiWaitHolder, Source, Waitable};
use crate::tick::Deadline;
use crate::waiters::WaiterList;

#[derive(Debug)]
struct SemaphoreState {
    count: u32,
    waiters: WaiterList,
}

/// A counter that threads wait on while it is zero.
#[doc(alias = "SemaphoreType")]
pub struct Semaphore {
    state: Mutex<SemaphoreState>,
    not_zero: Condition,
    max_count: u32,
}

impl Semaphore {
    /// # Panics
    ///
    /// Panics if `count` is more than `max_count`, or if `max_count` is zero.
    #[doc(alias = "InitializeSemaphore")]
    pub const fn new(count: u32, max_count: u32) -> Self {
        assert!(max_count >= 1 && count <= max_count);
        Self {
            state: Mutex::new(SemaphoreState {
                count,
                waiters: WaiterList::new(),
            }),
            not_zero: Condition::new(),
            max_count,
        }
    }

    /// Waits until the count is not zero and takes one.
    #[doc(alias = "AcquireSemaphore")]
    pub fn acquire(&self) {
        let mut state = self.state.lock();
        while state.count == 0 {
            state.wait(&self.not_zero);
        }
        state.count -= 1;
    }

    /// Takes one if the count is not zero.
    #[doc(alias = "TryAcquireSemaphore")]
    pub fn try_acquire(&self) -> bool {
        let mut state = self.state.lock();
        let is_available = state.count > 0;
        if is_available {
            state.count -= 1;
        }
        is_available
    }

    /// Like [`Self::acquire`], and returns false when the time is up.
    #[doc(alias = "TimedAcquireSemaphore")]
    pub fn acquire_timeout(&self, timeout: TimeSpan) -> bool {
        let deadline = Deadline::after(timeout);
        let mut state = self.state.lock();
        while state.count == 0 {
            if deadline.has_passed() {
                return false;
            }
            state.wait_until(&self.not_zero, deadline);
        }
        state.count -= 1;
        true
    }

    /// Adds `count` and wakes threads that wait.
    ///
    /// # Panics
    ///
    /// Panics if the count gets larger than the maximum.
    #[doc(alias = "ReleaseSemaphore")]
    pub fn release(&self, count: u32) {
        let mut state = self.state.lock();
        state.count += count;
        assert!(state.count <= self.max_count, "released too often");
        match count {
            1 => self.not_zero.notify_one(),
            _ => self.not_zero.notify_all(),
        }
        state.waiters.wake_all();
    }

    #[doc(alias = "GetCurrentSemaphoreCount")]
    pub fn count(&self) -> u32 {
        self.state.lock().count
    }
}

impl Waitable for Semaphore {
    fn access(&self, f: &mut dyn FnMut(&mut WaiterList, bool)) {
        let mut state = self.state.lock();
        let is_available = state.count > 0;
        f(&mut state.waiters, is_available);
    }
}

impl<'a> From<&'a Semaphore> for MultiWaitHolder<'a> {
    fn from(semaphore: &'a Semaphore) -> Self {
        Self::new(Source::Object(semaphore))
    }
}

impl fmt::Debug for Semaphore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Semaphore")
            .field("max_count", &self.max_count)
            .finish_non_exhaustive()
    }
}

/// A [`Semaphore`] of 16 bytes that a [`MultiWaitHolder`](crate::MultiWaitHolder) cannot wait for.
#[derive(Debug)]
#[doc(alias = "LightSemaphoreType")]
pub struct LightSemaphore {
    count: Mutex<u32>,
    not_zero: LightEvent,
    max_count: u32,
}

impl LightSemaphore {
    /// # Panics
    ///
    /// Panics if `count` is more than `max_count`, or if `max_count` is zero.
    #[doc(alias = "InitializeLightSemaphore")]
    pub const fn new(count: u32, max_count: u32) -> Self {
        assert!(max_count >= 1 && count <= max_count);
        Self {
            count: Mutex::new(count),
            not_zero: LightEvent::new(count > 0, ClearMode::Manual),
            max_count,
        }
    }

    /// Takes one, or gets the event ready to wait for.
    fn take_or_clear(&self) -> bool {
        let mut count = self.count.lock();
        let is_available = *count > 0;
        match is_available {
            true => *count -= 1,
            false => self.not_zero.clear(),
        }
        is_available
    }

    /// Waits until the count is not zero and takes one.
    #[doc(alias = "AcquireLightSemaphore")]
    pub fn acquire(&self) {
        while !self.take_or_clear() {
            self.not_zero.wait();
        }
    }

    /// Takes one if the count is not zero.
    #[doc(alias = "TryAcquireLightSemaphore")]
    pub fn try_acquire(&self) -> bool {
        let mut count = self.count.lock();
        let is_available = *count > 0;
        if is_available {
            *count -= 1;
        }
        is_available
    }

    /// Like [`Self::acquire`], and returns false when the time is up.
    #[doc(alias = "TimedAcquireLightSemaphore")]
    pub fn acquire_timeout(&self, timeout: TimeSpan) -> bool {
        let deadline = Deadline::after(timeout);
        while !self.take_or_clear() {
            if deadline.has_passed() {
                return false;
            }
            self.not_zero.wait_until(deadline);
        }
        true
    }

    /// Adds `count` and wakes threads that wait.
    ///
    /// # Panics
    ///
    /// Panics if the count gets larger than the maximum.
    #[doc(alias = "ReleaseLightSemaphore")]
    pub fn release(&self, count: u32) {
        {
            let mut current = self.count.lock();
            *current += count;
            assert!(*current <= self.max_count, "released too often");
        }
        self.not_zero.signal();
    }

    #[doc(alias = "GetCurrentLightSemaphoreCount")]
    pub fn count(&self) -> u32 {
        *self.count.lock()
    }
}
