// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Events that the interrupt of a device signals.

use ams_kern_arch::gic::{InterruptId, Trigger};
use ams_kern_base::interrupt::{self, Handler};
use ams_kern_base::sched;
use ams_kern_base::slab::{KRef, Kind, Object, Slab};
use ams_kern_core::scheduler::SyncKey;
use ams_results::{Result, svc};

/// An event for the interrupt of a device. The interrupt does not arrive again
/// before a [`reset`](Self::reset).
#[derive(Debug)]
#[doc(alias = "KInterruptEvent")]
pub struct InterruptEvent {
    key: Option<SyncKey>,
    id: Option<InterruptId>,
}

impl Object for InterruptEvent {
    const KIND: Kind = Kind::InterruptEvent;
    const EMPTY: Self = Self {
        key: None,
        id: None,
    };
    type Leftover = ();

    fn slab() -> &'static Slab<Self> {
        static SLAB: Slab<InterruptEvent> = Slab::new();
        &SLAB
    }

    fn destroy(&mut self) {
        if let Some(id) = self.id.take() {
            interrupt::unbind(id);
        }
        if let Some(key) = self.key.take() {
            sched::lock().remove_object(key);
        }
    }
}

impl InterruptEvent {
    /// Creates an event for an interrupt that no other one uses.
    pub fn new(id: usize, trigger: Trigger) -> Result<KRef<Self>> {
        let mut event = Self::slab().allocate().ok_or(svc::OUT_OF_RESOURCE)?;
        let id = InterruptId::new(id)
            .filter(|&id| interrupt::is_defined(id) && !id.is_local())
            .ok_or(svc::OUT_OF_RANGE)?;
        let key = sched::lock().create_object().ok_or(svc::OUT_OF_RESOURCE)?;
        event.key = Some(key);
        interrupt::bind(id, trigger, Handler::Signal(key))?;
        event.id = Some(id);
        Ok(event.share())
    }

    /// Returns the name for waiting.
    pub fn key(&self) -> SyncKey {
        self.key.expect("the event is not set up")
    }

    /// Returns the number of the interrupt.
    #[doc(alias = "GetInterruptId")]
    pub fn id(&self) -> InterruptId {
        self.id.expect("the event is not set up")
    }

    /// Lets the interrupt arrive again. Fails if it did not arrive since the last
    /// call.
    #[doc(alias = "Reset")]
    pub fn reset(&self) -> Result {
        let mut scheduler = sched::lock();
        if !scheduler.is_signaled(self.key()) {
            return Err(svc::INVALID_STATE);
        }
        scheduler.set_signaled(self.key(), false);
        interrupt::clear(self.id());
        Ok(())
    }
}
