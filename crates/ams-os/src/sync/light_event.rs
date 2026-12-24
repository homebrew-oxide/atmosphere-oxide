// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::sync::atomic::{AtomicU32, Ordering::*, fence};

use ams_results::svc;
use ams_svc::{ArbitrationType, SignalType, WAIT_INFINITE};
use ams_svc_user::{signal_to_address, wait_for_address};
use ams_util::TimeSpan;

use crate::tick::Deadline;
use crate::{ClearMode, expect_success};

const NO_WAITER: u32 = 0;
const HAS_WAITER: u32 = 1;
const SIGNALED: u32 = 2;

/// An event of four bytes. It needs the kernel only when a thread waits.
///
/// A [`MultiWaitHolder`](crate::MultiWaitHolder) cannot wait for it. Use [`Event`](crate::Event) for
/// that. It needs the system version 4.0.0.
#[derive(Debug)]
#[doc(alias = "LightEventType")]
pub struct LightEvent {
    state: AtomicU32,
    clear_mode: ClearMode,
}

/// The result of waiting in the kernel.
#[derive(PartialEq)]
enum Wait {
    Signaled,
    /// The state changed before the wait began.
    Changed,
    TimedOut,
}

impl LightEvent {
    #[doc(alias = "InitializeLightEvent")]
    pub const fn new(is_signaled: bool, clear_mode: ClearMode) -> Self {
        Self {
            state: AtomicU32::new(if is_signaled { SIGNALED } else { NO_WAITER }),
            clear_mode,
        }
    }

    fn replace(&self, old: u32, new: u32) -> bool {
        self.state
            .compare_exchange(old, new, AcqRel, Relaxed)
            .is_ok()
    }

    /// Signals the event. With [`ClearMode::Auto`] one waiting thread takes the signal, otherwise
    /// all of them wake up.
    #[doc(alias = "SignalLightEvent")]
    pub fn signal(&self) {
        // Both change the state from "has waiter" to "signaled" or, when no signal should be left,
        // back to the start.
        let (kind, count) = match self.clear_mode {
            ClearMode::Auto => (SignalType::SIGNAL_AND_MODIFY_BY_WAITING_COUNT_IF_EQUAL, 1),
            ClearMode::Manual => (SignalType::SIGNAL_AND_INCREMENT_IF_EQUAL, -1),
        };
        loop {
            fence(SeqCst);
            match self.state.load(Relaxed) {
                NO_WAITER => {
                    if self.replace(NO_WAITER, SIGNALED) {
                        return;
                    }
                }
                HAS_WAITER => {
                    match signal_to_address(&self.state, kind, HAS_WAITER as i32, count) {
                        Err(svc::INVALID_STATE) => {}
                        result => return expect_success(result),
                    }
                }
                _ => return,
            }
        }
    }

    /// Clears the event.
    #[doc(alias = "ClearLightEvent")]
    pub fn clear(&self) {
        self.replace(SIGNALED, NO_WAITER);
        // The caller looks for work next. That load must not pass the store, or a signal in between
        // is lost.
        fence(SeqCst);
    }

    fn wait_in_kernel(&self, timeout: i64) -> Wait {
        let kind = ArbitrationType::WAIT_IF_EQUAL;
        match wait_for_address(&self.state, kind, HAS_WAITER as i32, timeout) {
            Err(svc::INVALID_STATE) => Wait::Changed,
            Err(svc::TIMED_OUT) => Wait::TimedOut,
            result => {
                expect_success(result);
                Wait::Signaled
            }
        }
    }

    fn wait_with(&self, timeout: impl Fn() -> i64) -> bool {
        let result = loop {
            match self.state.load(Acquire) {
                SIGNALED => match self.clear_mode {
                    ClearMode::Manual => break true,
                    ClearMode::Auto => {
                        if self.replace(SIGNALED, NO_WAITER) {
                            break true;
                        }
                        continue;
                    }
                },
                NO_WAITER if !self.replace(NO_WAITER, HAS_WAITER) => continue,
                _ => {}
            }
            match self.wait_in_kernel(timeout()) {
                Wait::Signaled => break true,
                Wait::TimedOut => break false,
                // Somebody signaled in between, even if the event is clear again now.
                Wait::Changed if self.clear_mode == ClearMode::Manual => break true,
                Wait::Changed => {}
            }
        };
        fence(SeqCst);
        result
    }

    /// Waits for a signal.
    #[doc(alias = "WaitLightEvent")]
    pub fn wait(&self) {
        self.wait_with(|| WAIT_INFINITE);
    }

    /// Returns whether the event is signaled, and clears it with [`ClearMode::Auto`].
    #[doc(alias = "TryWaitLightEvent")]
    pub fn try_wait(&self) -> bool {
        let is_signaled = match self.clear_mode {
            ClearMode::Auto => self.replace(SIGNALED, NO_WAITER),
            ClearMode::Manual => self.state.load(Acquire) == SIGNALED,
        };
        fence(SeqCst);
        is_signaled
    }

    /// Waits for a signal, and returns false when the time is up.
    #[doc(alias = "TimedWaitLightEvent")]
    pub fn wait_timeout(&self, timeout: TimeSpan) -> bool {
        self.wait_until(Deadline::after(timeout))
    }

    pub(crate) fn wait_until(&self, deadline: Deadline) -> bool {
        self.wait_with(|| deadline.time_left().as_nanos())
    }
}
