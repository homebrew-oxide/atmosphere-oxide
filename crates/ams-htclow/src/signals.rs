// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_os::{ClearMode, Event, LoanSlot};

use crate::mux::{MAX_CHANNELS, MAX_TASKS};

/// What threads wait for without the lock of the state.
#[derive(Debug)]
pub(crate) struct Signals {
    /// There may be a packet about the connection to send.
    pub control: Event,
    /// There may be a packet of a channel to send.
    pub data: Event,
    /// A channel without flow control may have room for more, or has ended.
    pub room: Event,
    /// A task has ended.
    pub tasks: [Event; MAX_TASKS],
    /// A channel has changed its state.
    pub channels: [Event; MAX_CHANNELS],
    /// Buffers that callers lend to their channels.
    pub loans: [LoanSlot; MAX_CHANNELS],
}

impl Signals {
    pub const fn new() -> Self {
        Self {
            control: Event::new(false, ClearMode::Manual),
            data: Event::new(false, ClearMode::Manual),
            room: Event::new(false, ClearMode::Manual),
            tasks: [const { Event::new(false, ClearMode::Manual) }; MAX_TASKS],
            channels: [const { Event::new(false, ClearMode::Manual) }; MAX_CHANNELS],
            loans: [const { LoanSlot::new() }; MAX_CHANNELS],
        }
    }
}
