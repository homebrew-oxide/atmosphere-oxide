// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_results::Result;
use ams_svc::Handle;
use ams_svc_user::OwnedHandle;
use ams_util::TimeSpan;

use super::{ClearMode, Event, KernelEvent};
use crate::multi_wait::MultiWaitHolder;

/// Either an [`Event`] or a [`KernelEvent`], for code that hides from its users which one it has.
#[derive(Debug)]
#[doc(alias = "SystemEventType")]
pub enum SystemEvent {
    Process(Event),
    Kernel(KernelEvent),
}

macro_rules! forward {
    ($self:ident.$method:ident($($argument:expr)?)) => {
        match $self {
            Self::Process(event) => event.$method($($argument)?),
            Self::Kernel(event) => event.$method($($argument)?),
        }
    };
}

impl SystemEvent {
    /// Creates an event that is not signaled.
    ///
    /// # Errors
    ///
    /// See [`KernelEvent::create`].
    #[doc(alias = "CreateSystemEvent")]
    pub fn create(clear_mode: ClearMode, is_inter_process: bool) -> Result<Self> {
        Ok(match is_inter_process {
            true => Self::Kernel(KernelEvent::create(clear_mode)?),
            false => Self::Process(Event::new(false, clear_mode)),
        })
    }

    /// Returns the end that waits, which a service can copy to its client. An event of
    /// [`Self::Process`] has no handles.
    #[doc(alias = "GetReadableHandleOfSystemEvent")]
    pub fn readable(&self) -> Option<Handle> {
        match self {
            Self::Process(_) => None,
            Self::Kernel(event) => event.readable(),
        }
    }

    /// Returns the end that signals.
    #[doc(alias = "GetWritableHandleOfSystemEvent")]
    pub fn writable(&self) -> Option<Handle> {
        match self {
            Self::Process(_) => None,
            Self::Kernel(event) => event.writable(),
        }
    }

    /// Gives away the end that waits.
    #[doc(alias = "DetachReadableHandleOfSystemEvent")]
    pub fn take_readable(&mut self) -> Option<OwnedHandle> {
        match self {
            Self::Process(_) => None,
            Self::Kernel(event) => event.take_readable(),
        }
    }

    /// Gives away the end that signals.
    #[doc(alias = "DetachWritableHandleOfSystemEvent")]
    pub fn take_writable(&mut self) -> Option<OwnedHandle> {
        match self {
            Self::Process(_) => None,
            Self::Kernel(event) => event.take_writable(),
        }
    }

    #[doc(alias = "SignalSystemEvent")]
    pub fn signal(&self) {
        forward!(self.signal());
    }

    #[doc(alias = "ClearSystemEvent")]
    pub fn clear(&self) {
        forward!(self.clear());
    }

    /// Waits for a signal.
    #[doc(alias = "WaitSystemEvent")]
    pub fn wait(&self) {
        forward!(self.wait());
    }

    /// Returns whether the event is signaled, and clears it with [`ClearMode::Auto`].
    #[doc(alias = "TryWaitSystemEvent")]
    pub fn try_wait(&self) -> bool {
        forward!(self.try_wait())
    }

    /// Waits for a signal, and returns false when the time is up.
    #[doc(alias = "TimedWaitSystemEvent")]
    pub fn wait_timeout(&self, timeout: TimeSpan) -> bool {
        forward!(self.wait_timeout(timeout))
    }
}

impl From<KernelEvent> for SystemEvent {
    #[doc(alias = "AttachSystemEvent")]
    #[doc(alias = "AttachReadableHandleToSystemEvent")]
    #[doc(alias = "AttachWritableHandleToSystemEvent")]
    fn from(event: KernelEvent) -> Self {
        Self::Kernel(event)
    }
}

impl<'a> From<&'a SystemEvent> for MultiWaitHolder<'a> {
    fn from(event: &'a SystemEvent) -> Self {
        match event {
            SystemEvent::Process(event) => event.into(),
            SystemEvent::Kernel(event) => event.into(),
        }
    }
}
