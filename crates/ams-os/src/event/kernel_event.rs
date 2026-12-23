// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_results::{Result, os, svc};
use ams_svc::{Handle, WAIT_INFINITE};
use ams_svc_user::{
    OwnedHandle, clear_event, create_event, reset_signal, signal_event, wait_synchronization_single,
};
use ams_util::TimeSpan;

use super::ClearMode;
use crate::multi_wait::{MultiWaitHolder, Source};
use crate::tick::Deadline;
use crate::{abort_with, expect_success};

/// Waits for a handle, without end if there is no deadline.
///
/// With [`ClearMode::Auto`] this clears the signal. If another thread is faster, it waits again.
pub(super) fn wait_for_signal(
    handle: Handle,
    clear_mode: ClearMode,
    deadline: Option<Deadline>,
) -> bool {
    loop {
        let timeout = deadline.map_or(WAIT_INFINITE, |end| end.time_left().as_nanos());
        match wait_synchronization_single(handle, timeout) {
            Err(svc::CANCELLED) => {}
            Err(svc::TIMED_OUT) => return false,
            result => {
                expect_success(result);
                if clear_mode == ClearMode::Manual {
                    return true;
                }
                match reset_signal(handle) {
                    Err(svc::INVALID_STATE) => {}
                    result => {
                        expect_success(result);
                        return true;
                    }
                }
            }
        }
    }
}

pub(super) fn try_take_signal(handle: Handle, clear_mode: ClearMode) -> bool {
    match clear_mode {
        ClearMode::Auto => reset_signal(handle).is_ok(),
        ClearMode::Manual => {
            wait_for_signal(handle, clear_mode, Some(Deadline::after(TimeSpan::ZERO)))
        }
    }
}

/// An event of the kernel, which can go to another process.
///
/// It has one end that signals and one that waits. A process can have only one of them.
#[derive(Debug)]
#[doc(alias = "InterProcessEventType")]
pub struct KernelEvent {
    readable: Option<OwnedHandle>,
    writable: Option<OwnedHandle>,
    clear_mode: ClearMode,
}

impl KernelEvent {
    /// Creates an event with both ends.
    ///
    /// # Errors
    ///
    /// [`OUT_OF_RESOURCE`](os::OUT_OF_RESOURCE) if the kernel has no more events.
    #[doc(alias = "CreateInterProcessEvent")]
    pub fn create(clear_mode: ClearMode) -> Result<Self> {
        let (writable, readable) = create_event().map_err(|error| match error {
            svc::OUT_OF_RESOURCE => os::OUT_OF_RESOURCE,
            error => abort_with(error),
        })?;
        Ok(Self {
            readable: Some(readable),
            writable: Some(writable),
            clear_mode,
        })
    }

    /// Takes one or both ends of an event, for example from a message.
    ///
    /// # Panics
    ///
    /// Panics if there is no handle.
    #[doc(alias = "AttachInterProcessEvent")]
    pub const fn from_handles(
        readable: Option<OwnedHandle>,
        writable: Option<OwnedHandle>,
        clear_mode: ClearMode,
    ) -> Self {
        assert!(readable.is_some() || writable.is_some(), "no handle");
        Self {
            readable,
            writable,
            clear_mode,
        }
    }

    #[doc(alias = "GetReadableHandleOfSystemEvent")]
    pub fn readable(&self) -> Option<Handle> {
        self.readable.as_ref().map(OwnedHandle::raw)
    }

    #[doc(alias = "GetWritableHandleOfSystemEvent")]
    pub fn writable(&self) -> Option<Handle> {
        self.writable.as_ref().map(OwnedHandle::raw)
    }

    /// Gives away the end that waits.
    #[doc(alias = "DetachReadableHandleOfInterProcessEvent")]
    #[doc(alias = "DetachReadableHandleOfSystemEvent")]
    pub fn take_readable(&mut self) -> Option<OwnedHandle> {
        self.readable.take()
    }

    /// Gives away the end that signals.
    #[doc(alias = "DetachWritableHandleOfInterProcessEvent")]
    #[doc(alias = "DetachWritableHandleOfSystemEvent")]
    pub fn take_writable(&mut self) -> Option<OwnedHandle> {
        self.writable.take()
    }

    fn expect_readable(&self) -> Handle {
        self.readable().expect("no readable end")
    }

    /// Signals the event.
    ///
    /// # Panics
    ///
    /// Panics without a writable end.
    #[doc(alias = "SignalInterProcessEvent")]
    pub fn signal(&self) {
        expect_success(signal_event(self.writable().expect("no writable end")));
    }

    /// Clears the event, for which any end is enough.
    #[doc(alias = "ClearInterProcessEvent")]
    pub fn clear(&self) {
        let handle = self.readable().or(self.writable());
        expect_success(clear_event(handle.expect("no end left")));
    }

    /// Waits for a signal.
    ///
    /// # Panics
    ///
    /// This and the other ways to wait panic without a readable end.
    #[doc(alias = "WaitInterProcessEvent")]
    pub fn wait(&self) {
        wait_for_signal(self.expect_readable(), self.clear_mode, None);
    }

    /// Returns whether the event is signaled, and clears it with [`ClearMode::Auto`].
    #[doc(alias = "TryWaitInterProcessEvent")]
    pub fn try_wait(&self) -> bool {
        try_take_signal(self.expect_readable(), self.clear_mode)
    }

    /// Waits for a signal, and returns false when the time is up.
    #[doc(alias = "TimedWaitInterProcessEvent")]
    pub fn wait_timeout(&self, timeout: TimeSpan) -> bool {
        let deadline = Deadline::after(timeout);
        wait_for_signal(self.expect_readable(), self.clear_mode, Some(deadline))
    }
}

/// Panics if the event has no readable end.
impl<'a> From<&'a KernelEvent> for MultiWaitHolder<'a> {
    fn from(event: &'a KernelEvent) -> Self {
        Self::new(Source::Handle(event.expect_readable()))
    }
}
