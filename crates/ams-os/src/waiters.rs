// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The link between an object and the multi-waits that wait for it.

use core::cell::Cell;

use ams_svc::Handle;
use ams_svc_user::{cancel_synchronization, current_thread_handle};
use ams_util::intrusive::{List, ListLink, ListLinked};

use crate::expect_success;
use crate::sync::Mutex;

/// The state of one call that waits for several objects.
#[derive(Debug)]
pub(crate) struct WaitState {
    thread: Handle,
    /// The index of the first object that woke the thread.
    signaled: Mutex<Option<usize>>,
}

impl WaitState {
    pub fn new() -> Self {
        Self {
            thread: current_thread_handle(),
            signaled: Mutex::new(None),
        }
    }

    pub fn signaled(&self) -> Option<usize> {
        *self.signaled.lock()
    }

    /// Ends the wait in the kernel, unless an object has done so already. Without an index the
    /// thread only looks at its timers again.
    #[doc(alias = "NotifyAndWakeupThread")]
    fn wake(&self, index: Option<usize>) {
        let mut signaled = self.signaled.lock();
        if signaled.is_none() {
            *signaled = index;
            expect_success(cancel_synchronization(self.thread));
        }
    }
}

/// The part of a holder that an object can reach while a thread waits.
#[derive(Debug)]
pub(crate) struct Waiter {
    link: ListLink<Waiter>,
    wait: Cell<*const WaitState>,
    index: Cell<usize>,
}

// SAFETY: The method always returns the same field.
unsafe impl ListLinked<Waiter> for Waiter {
    fn list_link(&self) -> &ListLink<Self> {
        &self.link
    }
}

impl Waiter {
    pub const fn new() -> Self {
        Self {
            link: ListLink::new(),
            wait: Cell::new(core::ptr::null()),
            index: Cell::new(0),
        }
    }
}

/// The waiters of an object. The lock of the object protects the list and everything in it.
#[derive(Debug)]
#[doc(alias = "MultiWaitObjectList")]
pub(crate) struct WaiterList(List<'static, Waiter, Waiter>);

// SAFETY: Every access to a linked waiter goes through its list, which only one thread uses at a
// time. The thread that owns the waiter leaves it alone while it is linked.
unsafe impl Send for WaiterList {}

impl WaiterList {
    pub const fn new() -> Self {
        Self(List::new())
    }

    /// # Safety
    ///
    /// The waiter must be [removed](Self::remove) before it or `wait` go away or move.
    pub unsafe fn add(&mut self, waiter: &Waiter, wait: &WaitState, index: usize) {
        waiter.wait.set(wait);
        waiter.index.set(index);
        // SAFETY: The caller removes the waiter before its real lifetime ends.
        self.0.push_back(unsafe { &*core::ptr::from_ref(waiter) });
    }

    /// # Safety
    ///
    /// The waiter must be in this list.
    pub unsafe fn remove(&mut self, waiter: &Waiter) {
        // SAFETY: The caller guarantees it.
        unsafe { self.0.remove(waiter) };
    }

    /// Wakes every thread that waits for the object, because it is signaled.
    #[doc(alias = "WakeupAllMultiWaitThreadsUnsafe")]
    pub fn wake_all(&self) {
        self.for_each(|wait, index| wait.wake(Some(index)));
    }

    /// Lets every thread that waits for the object look at its timers again.
    #[doc(alias = "BroadcastToUpdateObjectStateUnsafe")]
    pub fn update_all(&self) {
        self.for_each(|wait, _| wait.wake(None));
    }

    fn for_each(&self, f: impl Fn(&WaitState, usize)) {
        for waiter in &self.0 {
            // SAFETY: The state is valid as long as the waiter is in the list.
            let wait = unsafe { &*waiter.wait.get() };
            f(wait, waiter.index.get());
        }
    }
}
