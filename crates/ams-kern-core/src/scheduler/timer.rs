// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Waking threads at a time.

use ams_results::svc;

use super::{RunState, Scheduler, ThreadEntry};
use crate::arena::{Index, Table};
use crate::cpu::CoreId;

/// How long a thread waits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Timeout {
    /// Do not wait.
    Poll,
    /// Wait until this tick of the system counter.
    At(i64),
    Forever,
}

impl Timeout {
    /// Reads the form in which zero means not to wait, and negative numbers to
    /// wait without an end.
    pub const fn from_ticks(ticks: i64) -> Self {
        match ticks {
            0 => Self::Poll,
            1.. => Self::At(ticks),
            _ => Self::Forever,
        }
    }
}

/// When a thread wakes up. Timers for the same tick keep their order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Timer {
    tick: i64,
    sequence: u64,
    /// The core whose hardware timer is in charge.
    core: CoreId,
}

/// The threads as nodes of the timer trees.
pub(super) struct TimerNodes<'a>(pub &'a mut Table<ThreadEntry>);

impl Scheduler {
    pub(super) fn set_timer(&mut self, index: Index, timeout: Timeout) {
        let Timeout::At(tick) = timeout else {
            return;
        };
        let core = self.threads.at(self.current()).status.current_core();
        let sequence = self.next_sequence();
        let weight = self.weight();
        self.threads.at_mut(index).timer = Some(Timer {
            tick,
            sequence,
            core,
        });
        let state = &mut self.cores[core.index()];
        let mut nodes = TimerNodes(&mut self.threads);
        state.timers.insert(&mut nodes, index, weight);
        if state.timers.first(&nodes) == Some(index) {
            state.new_deadline = Some(tick);
        }
    }

    pub(super) fn cancel_timer(&mut self, index: Index) {
        if let Some(timer) = self.threads.at(index).timer {
            self.cores[timer.core.index()]
                .timers
                .remove(&mut TimerNodes(&mut self.threads), index);
            self.threads.at_mut(index).timer = None;
        }
    }

    /// Takes the tick for which the hardware timer of this core has to be set.
    /// Returns `None` if it stays as it is.
    pub fn take_deadline(&mut self, core: CoreId) -> Option<i64> {
        self.cores[core.index()].new_deadline.take()
    }

    /// Wakes the threads whose time is over. Returns the next tick for which the
    /// hardware timer of the core has to be set.
    #[doc(alias = "DoInterruptTaskImpl")]
    pub fn expire_timers(&mut self, core: CoreId, now: i64) -> Option<i64> {
        self.cores[core.index()].new_deadline = None;
        loop {
            let timers = &self.cores[core.index()].timers;
            let index = timers.first(&TimerNodes(&mut self.threads))?;
            let tick = self.threads.at(index).timer?.tick;
            if tick > now {
                return Some(tick);
            }
            self.cancel_timer(index);
            if self.threads.at(index).raw_state.state() == RunState::Waiting {
                self.cancel_wait(index, svc::TIMED_OUT);
            }
        }
    }
}
