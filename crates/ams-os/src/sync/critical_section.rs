// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::sync::atomic::{AtomicU32, Ordering::*};

use ams_svc::{Handle, WAIT_INFINITE};
use ams_svc_user::{
    arbitrate_lock, arbitrate_unlock, current_thread_handle, signal_process_wide_key,
    wait_process_wide_key, with_thread_local_region,
};

use crate::expect_success;
use crate::tick::Deadline;

/// A lock without data, on which the other locks build. It takes four bytes.
///
/// It holds the handle of its owner. The kernel only gets involved when a thread has to wait. Waiting
/// threads get the lock in the order of their priority.
#[derive(Debug, Default)]
#[doc(alias = "InternalCriticalSection")]
pub struct CriticalSection {
    owner: AtomicU32,
}

/// Locks do not work while the thread cannot be preempted, because the owner may never run then.
fn assert_can_block() {
    debug_assert!(
        with_thread_local_region(|region| region.disable_count.load(Relaxed)) == 0,
        "blocking lock while holding a busy mutex"
    );
}

/// Returns the handle of the current thread, which marks it as the owner.
///
/// Without a handle the lock would stay free. Only threads that something else than this crate has
/// created can be without one.
#[inline]
fn own_handle() -> Handle {
    let own = current_thread_handle();
    assert!(own != Handle::INVALID, "the thread has no handle");
    own
}

impl CriticalSection {
    pub const fn new() -> Self {
        Self {
            owner: AtomicU32::new(Handle::INVALID.0),
        }
    }

    /// Waits for the lock and takes it.
    #[doc(alias = "Enter")]
    #[inline]
    pub fn lock(&self) {
        assert_can_block();
        let own = own_handle();
        let taken = self.owner.compare_exchange(0, own.0, Acquire, Relaxed);
        if let Err(owner) = taken {
            self.lock_contended(own, owner);
        }
    }

    #[cold]
    fn lock_contended(&self, own: Handle, mut owner: u32) {
        loop {
            // Only the kernel can make this thread the owner here.
            if owner & !Handle::WAIT_MASK == own.0 {
                return;
            }
            let next = match owner {
                0 => own.0,
                owner => owner | Handle::WAIT_MASK,
            };
            if next != owner
                && let Err(changed) = self.owner.compare_exchange(owner, next, Acquire, Relaxed)
            {
                owner = changed;
                continue;
            }
            if owner == 0 {
                return;
            }
            let owner_handle = Handle(owner & !Handle::WAIT_MASK);
            expect_success(arbitrate_lock(owner_handle, &self.owner, own));
            owner = self.owner.load(Acquire);
        }
    }

    /// Takes the lock if it is free.
    #[doc(alias = "TryEnter")]
    #[inline]
    pub fn try_lock(&self) -> bool {
        assert_can_block();
        let own = own_handle();
        self.owner
            .compare_exchange(0, own.0, Acquire, Relaxed)
            .is_ok()
    }

    /// Gives the lock back.
    ///
    /// # Panics
    ///
    /// Panics if the current thread does not own the lock.
    #[doc(alias = "Leave")]
    #[inline]
    pub fn unlock(&self) {
        let own = current_thread_handle();
        if let Err(owner) = self.owner.compare_exchange(own.0, 0, Release, Relaxed) {
            assert!(
                owner == own.0 | Handle::WAIT_MASK,
                "not the owner of the lock"
            );
            expect_success(arbitrate_unlock(&self.owner));
        }
    }

    #[inline]
    pub fn is_locked_by_current_thread(&self) -> bool {
        let own = current_thread_handle();
        own != Handle::INVALID && self.owner.load(Relaxed) & !Handle::WAIT_MASK == own.0
    }
}

/// Threads that wait until another thread signals. It takes four bytes.
#[derive(Debug, Default)]
#[doc(alias = "InternalConditionVariable")]
pub struct Condition {
    /// The kernel sets this to one while threads wait.
    has_waiters: AtomicU32,
}

impl Condition {
    pub const fn new() -> Self {
        Self {
            has_waiters: AtomicU32::new(0),
        }
    }

    /// Wakes the waiting thread with the highest priority.
    #[doc(alias = "Signal")]
    pub fn notify_one(&self) {
        signal_process_wide_key(&self.has_waiters, 1);
    }

    /// Wakes all waiting threads.
    #[doc(alias = "Broadcast")]
    pub fn notify_all(&self) {
        signal_process_wide_key(&self.has_waiters, -1);
    }

    /// Releases the lock, waits for a signal and takes the lock again.
    ///
    /// # Panics
    ///
    /// Panics if the current thread does not own the lock.
    #[doc(alias = "Wait")]
    pub(crate) fn wait(&self, lock: &CriticalSection) {
        self.wait_raw(lock, WAIT_INFINITE);
    }

    /// Like [`Self::wait`], and returns false when the time is up. The thread owns the lock either
    /// way.
    #[doc(alias = "TimedWait")]
    pub(crate) fn wait_until(&self, lock: &CriticalSection, deadline: Deadline) -> bool {
        let time_left = deadline.time_left().as_nanos();
        time_left > 0 && self.wait_raw(lock, time_left)
    }

    fn wait_raw(&self, lock: &CriticalSection, timeout: i64) -> bool {
        assert!(
            lock.is_locked_by_current_thread(),
            "not the owner of the lock"
        );
        let own = current_thread_handle();
        match wait_process_wide_key(&lock.owner, &self.has_waiters, own, timeout) {
            Err(ams_results::svc::TIMED_OUT) => {
                lock.lock();
                false
            }
            result => {
                expect_success(result);
                true
            }
        }
    }
}
