// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use ams_util::TimeSpan;

use super::ClearMode;
use crate::multi_wait::{MultiWaitHolder, Source, Waitable};
use crate::sync::{Condition, Mutex, MutexGuard};
use crate::tick::Deadline;
use crate::waiters::WaiterList;

struct State {
    is_signaled: bool,
    /// Counts the signals that wake every thread. It lets a waiting thread notice a signal that is
    /// already cleared again.
    broadcasts: u64,
    waiters: WaiterList,
}

/// An event inside of the process.
#[doc(alias = "EventType")]
pub struct Event {
    state: Mutex<State>,
    signaled: Condition,
    clear_mode: ClearMode,
}

impl Event {
    #[doc(alias = "InitializeEvent")]
    pub const fn new(is_signaled: bool, clear_mode: ClearMode) -> Self {
        Self {
            state: Mutex::new(State {
                is_signaled,
                broadcasts: 0,
                waiters: WaiterList::new(),
            }),
            signaled: Condition::new(),
            clear_mode,
        }
    }

    /// Signals the event. With [`ClearMode::Auto`] one waiting thread takes the signal, otherwise
    /// all of them wake up.
    #[doc(alias = "SignalEvent")]
    pub fn signal(&self) {
        let mut state = self.state.lock();
        if state.is_signaled {
            return;
        }
        state.is_signaled = true;
        match self.clear_mode {
            ClearMode::Auto => self.signaled.notify_one(),
            ClearMode::Manual => {
                state.broadcasts += 1;
                self.signaled.notify_all();
            }
        }
        state.waiters.wake_all();
    }

    /// Clears the event.
    #[doc(alias = "ClearEvent")]
    pub fn clear(&self) {
        self.state.lock().is_signaled = false;
    }

    /// Calls `wait` until there is a signal, and takes it. Returns false when `wait` does.
    fn wait_with(&self, mut wait: impl FnMut(&mut MutexGuard<'_, State>) -> bool) -> bool {
        let mut state = self.state.lock();
        let broadcasts = state.broadcasts;
        while !state.is_signaled && state.broadcasts == broadcasts {
            if !wait(&mut state) {
                return false;
            }
        }
        self.take_signal(&mut state);
        true
    }

    fn take_signal(&self, state: &mut State) -> bool {
        let is_signaled = state.is_signaled;
        if self.clear_mode == ClearMode::Auto {
            state.is_signaled = false;
        }
        is_signaled
    }

    /// Waits for a signal.
    #[doc(alias = "WaitEvent")]
    pub fn wait(&self) {
        self.wait_with(|state| {
            state.wait(&self.signaled);
            true
        });
    }

    /// Returns whether the event is signaled, and clears it with [`ClearMode::Auto`].
    #[doc(alias = "TryWaitEvent")]
    pub fn try_wait(&self) -> bool {
        self.take_signal(&mut self.state.lock())
    }

    /// Waits for a signal, and returns false when the time is up.
    #[doc(alias = "TimedWaitEvent")]
    pub fn wait_timeout(&self, timeout: TimeSpan) -> bool {
        let deadline = Deadline::after(timeout);
        self.wait_with(|state| state.wait_until(&self.signaled, deadline))
    }
}

impl Waitable for Event {
    fn access(&self, f: &mut dyn FnMut(&mut WaiterList, bool)) {
        let mut state = self.state.lock();
        let is_signaled = state.is_signaled;
        f(&mut state.waiters, is_signaled);
    }
}

impl<'a> From<&'a Event> for MultiWaitHolder<'a> {
    fn from(event: &'a Event) -> Self {
        Self::new(Source::Object(event))
    }
}

impl fmt::Debug for Event {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Event")
            .field("clear_mode", &self.clear_mode)
            .finish_non_exhaustive()
    }
}
