// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_svc::{Handle, InterruptType};
use ams_svc_user::{OwnedHandle, clear_event, create_interrupt_event};
use ams_util::TimeSpan;

use super::ClearMode;
use super::kernel_event::{try_take_signal, wait_for_signal};
use crate::expect_success;
use crate::multi_wait::{MultiWaitHolder, Source};
use crate::tick::Deadline;

/// An event that a hardware interrupt signals.
#[derive(Debug)]
#[doc(alias = "InterruptEventType")]
pub struct InterruptEvent {
    handle: OwnedHandle,
    clear_mode: ClearMode,
}

impl InterruptEvent {
    /// Takes an interrupt. It triggers on the edge with [`ClearMode::Auto`] and on the level with
    /// [`ClearMode::Manual`].
    ///
    /// # Panics
    ///
    /// Panics if the process has no permission for the interrupt, or if something else uses it.
    #[doc(alias = "InitializeInterruptEvent")]
    pub fn new(interrupt: i32, clear_mode: ClearMode) -> Self {
        let kind = match clear_mode {
            ClearMode::Auto => InterruptType::EDGE,
            ClearMode::Manual => InterruptType::LEVEL,
        };
        Self {
            handle: expect_success(create_interrupt_event(interrupt, kind)),
            clear_mode,
        }
    }

    #[doc(alias = "GetInterruptEventHandle")]
    pub fn handle(&self) -> Handle {
        self.handle.raw()
    }

    /// Waits for an interrupt.
    #[doc(alias = "WaitInterruptEvent")]
    pub fn wait(&self) {
        wait_for_signal(self.handle(), self.clear_mode, None);
    }

    /// Returns whether there was an interrupt, and clears it with [`ClearMode::Auto`].
    #[doc(alias = "TryWaitInterruptEvent")]
    pub fn try_wait(&self) -> bool {
        try_take_signal(self.handle(), self.clear_mode)
    }

    /// Waits for an interrupt, and returns false when the time is up.
    #[doc(alias = "TimedWaitInterruptEvent")]
    pub fn wait_timeout(&self, timeout: TimeSpan) -> bool {
        let deadline = Deadline::after(timeout);
        wait_for_signal(self.handle(), self.clear_mode, Some(deadline))
    }

    /// Clears the event, so that the interrupt can trigger again.
    #[doc(alias = "ClearInterruptEvent")]
    pub fn clear(&self) {
        expect_success(clear_event(self.handle()));
    }
}

impl<'a> From<&'a InterruptEvent> for MultiWaitHolder<'a> {
    fn from(event: &'a InterruptEvent) -> Self {
        Self::new(Source::Handle(event.handle()))
    }
}
