// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use ams_os::{ClearMode, Event, LightEvent, MultiWait, MultiWaitHolder, wait_any};

/// The number of handlers that a loop can take.
pub const MAX_EVENT_HANDLERS: usize = 15;

/// Reacts to an event on the thread of an [`EventLoop`].
#[doc(alias = "IEventHandler")]
pub trait EventHandler {
    /// Returns what the loop waits for.
    fn event(&self) -> MultiWaitHolder<'_>;

    /// Runs when the event is signaled. This also has to clear it.
    #[doc(alias = "HandleEvent")]
    fn handle_event(&self);
}

/// Waits for the events of several handlers and calls them, until another thread stops it.
#[doc(alias = "EventHandlerManager")]
pub struct EventLoop {
    stop: Event,
    entered: LightEvent,
    exited: LightEvent,
}

impl EventLoop {
    pub const fn new() -> Self {
        Self {
            stop: Event::new(false, ClearMode::Manual),
            entered: LightEvent::new(false, ClearMode::Manual),
            exited: LightEvent::new(true, ClearMode::Manual),
        }
    }

    /// Handles events on the current thread until [`Self::request_stop`].
    ///
    /// # Panics
    ///
    /// Panics if there are more than [`MAX_EVENT_HANDLERS`] handlers.
    #[doc(alias = "LoopAuto")]
    pub fn run(&self, handlers: &[&dyn EventHandler]) {
        assert!(handlers.len() <= MAX_EVENT_HANDLERS, "too many handlers");
        let mut events = MultiWait::<{ MAX_EVENT_HANDLERS + 1 }>::new();
        events.link(&self.stop);
        for handler in handlers {
            events.link(handler.event());
        }

        self.exited.clear();
        self.entered.signal();
        loop {
            match wait_any(&mut events) {
                0 => break,
                index => handlers[index - 1].handle_event(),
            }
        }
        self.stop.clear();
        self.entered.clear();
        self.exited.signal();
    }

    /// Waits until a thread is in [`Self::run`].
    #[doc(alias = "WaitLoopEnter")]
    pub fn wait_until_running(&self) {
        self.entered.wait();
    }

    /// Waits until no thread is in [`Self::run`].
    #[doc(alias = "WaitLoopExit")]
    pub fn wait_until_stopped(&self) {
        self.exited.wait();
    }

    /// Makes [`Self::run`] return, after the handler that runs at the moment.
    #[doc(alias = "RequestStop")]
    pub fn request_stop(&self) {
        self.stop.signal();
    }
}

impl Default for EventLoop {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for EventLoop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EventLoop").finish_non_exhaustive()
    }
}
