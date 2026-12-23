// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use ams_util::TimeSpan;

use super::ClearMode;
use crate::multi_wait::{MultiWaitHolder, Source, Waitable};
use crate::sync::{Condition, Mutex, MutexGuard};
use crate::tick::{Deadline, uptime};
use crate::waiters::WaiterList;

#[derive(Clone, Copy)]
#[doc(alias = "TimerState")]
enum Timer {
    Stopped,
    OneShot {
        next: TimeSpan,
    },
    Periodic {
        next: TimeSpan,
        first: TimeSpan,
        interval: TimeSpan,
    },
}

impl Timer {
    fn next(self) -> Option<TimeSpan> {
        match self {
            Self::Stopped => None,
            Self::OneShot { next } | Self::Periodic { next, .. } => Some(next),
        }
    }

    /// Moves on to the next time if this one has come. Returns whether it has.
    #[doc(alias = "UpdateSignalStateAndRecalcNextTimeToWakeupUnsafe")]
    fn advance(&mut self, now: TimeSpan) -> bool {
        if self.next().is_none_or(|next| next > now) {
            return false;
        }
        *self = match *self {
            Self::Stopped | Self::OneShot { .. } => Self::Stopped,
            Self::Periodic {
                next,
                first,
                interval,
            } => Self::Periodic {
                next: next_period(next, first, interval, now),
                first,
                interval,
            },
        };
        true
    }
}

/// Returns when a periodic timer signals after `now`. If it is late by more than a period, it skips
/// the missed ones.
fn next_period(next: TimeSpan, first: TimeSpan, interval: TimeSpan, now: TimeSpan) -> TimeSpan {
    let next = saturating_add(next, interval);
    if next >= now {
        return next;
    }
    let periods = (now - first).as_nanos() / interval.as_nanos() + 1;
    let elapsed = periods.saturating_mul(interval.as_nanos());
    saturating_add(TimeSpan::from_nanos(elapsed), first)
}

#[doc(alias = "SaturatedAdd")]
fn saturating_add(a: TimeSpan, b: TimeSpan) -> TimeSpan {
    TimeSpan::from_nanos(a.as_nanos().saturating_add(b.as_nanos()))
}

struct State {
    timer: Timer,
    is_signaled: bool,
    /// Counts the signals that wake every thread. It lets a waiting thread notice a signal that is
    /// already cleared again.
    broadcasts: u64,
    waiters: WaiterList,
}

/// An event that signals itself after some time.
///
/// It does not need a thread or a timer of the kernel. The threads that wait for it wake up at the
/// right time.
#[doc(alias = "TimerEventType")]
pub struct TimerEvent {
    state: Mutex<State>,
    changed: Condition,
    clear_mode: ClearMode,
}

impl TimerEvent {
    /// Creates a timer that is stopped.
    #[doc(alias = "InitializeTimerEvent")]
    pub const fn new(clear_mode: ClearMode) -> Self {
        Self {
            state: Mutex::new(State {
                timer: Timer::Stopped,
                is_signaled: false,
                broadcasts: 0,
                waiters: WaiterList::new(),
            }),
            changed: Condition::new(),
            clear_mode,
        }
    }

    /// Signals once after the given time.
    ///
    /// # Panics
    ///
    /// Panics if the time is negative.
    #[doc(alias = "StartOneShotTimerEvent")]
    pub fn start_one_shot(&self, first: TimeSpan) {
        assert!(first >= TimeSpan::ZERO, "a time in the past");
        let next = saturating_add(uptime(), first);
        self.set_timer(Timer::OneShot { next });
    }

    /// Signals after the time `first` and then after every `interval`.
    ///
    /// # Panics
    ///
    /// Panics if `first` is negative or if `interval` is not positive.
    #[doc(alias = "StartPeriodicTimerEvent")]
    pub fn start_periodic(&self, first: TimeSpan, interval: TimeSpan) {
        assert!(first >= TimeSpan::ZERO, "a time in the past");
        assert!(interval > TimeSpan::ZERO, "an interval of nothing");
        self.set_timer(Timer::Periodic {
            next: saturating_add(uptime(), first),
            first,
            interval,
        });
    }

    /// Stops the timer. A signal that happened stays.
    #[doc(alias = "StopTimerEvent")]
    pub fn stop(&self) {
        self.set_timer(Timer::Stopped);
    }

    /// Sets the timer and lets all waiting threads look at it.
    fn set_timer(&self, timer: Timer) {
        let mut state = self.state.lock();
        state.timer = timer;
        self.changed.notify_all();
        // The timer has not signaled. Upstream wakes the threads as if it had.
        state.waiters.update_all();
    }

    /// Signals the event now. The timer goes on.
    #[doc(alias = "SignalTimerEvent")]
    pub fn signal(&self) {
        let mut state = self.state.lock();
        if !state.is_signaled {
            state.timer.advance(uptime());
            self.set_signal(&mut state);
        }
    }

    #[doc(alias = "SignalTimerEventImplUnsafe")]
    fn set_signal(&self, state: &mut State) {
        state.is_signaled = true;
        match self.clear_mode {
            ClearMode::Auto => self.changed.notify_one(),
            ClearMode::Manual => {
                state.broadcasts += 1;
                self.changed.notify_all();
            }
        }
        state.waiters.wake_all();
    }

    fn update(&self, state: &mut State) {
        if state.timer.advance(uptime()) {
            self.set_signal(state);
        }
    }

    /// Clears the event. The timer goes on.
    #[doc(alias = "ClearTimerEvent")]
    pub fn clear(&self) {
        let mut state = self.state.lock();
        self.update(&mut state);
        state.is_signaled = false;
    }

    fn take_signal(&self, state: &mut State) -> bool {
        let is_signaled = state.is_signaled;
        if self.clear_mode == ClearMode::Auto {
            state.is_signaled = false;
        }
        is_signaled
    }

    /// Waits for a signal.
    #[doc(alias = "WaitTimerEvent")]
    pub fn wait(&self) {
        let mut state = self.state.lock();
        let broadcasts = state.broadcasts;
        while !state.is_signaled && state.broadcasts == broadcasts {
            self.update(&mut state);
            if !state.is_signaled {
                self.wait_for_change(&mut state);
            }
        }
        self.take_signal(&mut state);
    }

    fn wait_for_change(&self, state: &mut MutexGuard<'_, State>) {
        match state.timer.next() {
            None => state.wait(&self.changed),
            Some(next) => {
                state.wait_until(&self.changed, Deadline::after(next - uptime()));
            }
        }
    }

    /// Returns whether the event is signaled, and clears it with [`ClearMode::Auto`].
    #[doc(alias = "TryWaitTimerEvent")]
    pub fn try_wait(&self) -> bool {
        let mut state = self.state.lock();
        self.update(&mut state);
        self.take_signal(&mut state)
    }
}

impl Waitable for TimerEvent {
    fn access(&self, f: &mut dyn FnMut(&mut WaiterList, bool)) {
        let mut state = self.state.lock();
        // The caller learns about the signal, so there is no need to wake it.
        if state.timer.advance(uptime()) {
            state.is_signaled = true;
        }
        let is_signaled = state.is_signaled;
        f(&mut state.waiters, is_signaled);
    }

    fn wakeup_time(&self) -> TimeSpan {
        let next = self.state.lock().timer.next();
        next.unwrap_or(TimeSpan::from_nanos(i64::MAX))
    }
}

impl<'a> From<&'a TimerEvent> for MultiWaitHolder<'a> {
    fn from(event: &'a TimerEvent) -> Self {
        Self::new(Source::Object(event))
    }
}

impl fmt::Debug for TimerEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TimerEvent")
            .field("clear_mode", &self.clear_mode)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn at(nanoseconds: i64) -> TimeSpan {
        TimeSpan::from_nanos(nanoseconds)
    }

    #[test]
    fn one_shot_signals_once() {
        let mut timer = Timer::OneShot { next: at(10) };
        assert!(!timer.advance(at(9)));
        assert!(timer.advance(at(10)));
        assert!(!timer.advance(at(100)));
        assert_eq!(timer.next(), None);
    }

    #[test]
    fn periodic_skips_missed_periods() {
        let mut timer = Timer::Periodic {
            next: at(103),
            first: at(3),
            interval: at(10),
        };
        assert!(timer.advance(at(103)));
        assert_eq!(timer.next(), Some(at(113)));
        assert!(timer.advance(at(120)));
        assert_eq!(timer.next(), Some(at(123)));
        assert!(timer.advance(at(157)));
        assert_eq!(timer.next(), Some(at(163)));
        assert!(!timer.advance(at(162)));
    }

    #[test]
    fn times_saturate() {
        let max = at(i64::MAX);
        assert_eq!(saturating_add(max, at(1)), max);
        assert_eq!(next_period(at(1), at(0), at(i64::MAX - 5), max), max);
    }
}
