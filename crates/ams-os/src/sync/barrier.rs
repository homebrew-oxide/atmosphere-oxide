// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use super::critical_section::Condition;
use super::mutex::Mutex;

#[derive(Debug)]
struct State {
    waiting: u32,
    /// Counts how often the barrier opened.
    generation: u64,
}

/// A point that a number of threads must reach before any of them goes on.
#[derive(Debug)]
#[doc(alias = "BarrierType")]
pub struct Barrier {
    state: Mutex<State>,
    opened: Condition,
    threads: u32,
}

impl Barrier {
    /// # Panics
    ///
    /// Panics if `threads` is zero.
    #[doc(alias = "InitializeBarrier")]
    pub const fn new(threads: u32) -> Self {
        assert!(threads >= 1);
        Self {
            state: Mutex::new(State {
                waiting: 0,
                generation: 0,
            }),
            opened: Condition::new(),
            threads,
        }
    }

    /// Waits until as many threads as the barrier needs have called this. Then it starts over.
    #[doc(alias = "AwaitBarrier")]
    pub fn wait(&self) {
        let mut state = self.state.lock();
        state.waiting += 1;
        if state.waiting >= self.threads {
            state.waiting = 0;
            state.generation += 1;
            self.opened.notify_all();
        } else {
            let generation = state.generation;
            while state.generation == generation {
                state.wait(&self.opened);
            }
        }
    }
}
