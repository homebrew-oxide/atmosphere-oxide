// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Events that one process signals and another one waits for.

use ams_kern_base::resource_limit::Reservation;
use ams_kern_base::sched;
use ams_kern_base::slab::{KRef, Kind, Object, Slab};
use ams_kern_core::resource::Resource;
use ams_kern_core::scheduler::SyncKey;
use ams_results::{Result, svc};

use crate::process::Process;

/// An event that stays signaled until a thread resets it.
///
/// The handles for both ends name the same object.
#[derive(Debug)]
#[doc(alias = "KEvent")]
#[doc(alias = "KReadableEvent")]
pub struct Event {
    key: Option<SyncKey>,
    owner: Option<KRef<Process>>,
    reservation: Option<Reservation>,
}

impl Object for Event {
    const KIND: Kind = Kind::Event;
    const EMPTY: Self = Self {
        key: None,
        owner: None,
        reservation: None,
    };
    type Leftover = (Option<Reservation>, Option<KRef<Process>>);

    fn slab() -> &'static Slab<Self> {
        static SLAB: Slab<Event> = Slab::new();
        &SLAB
    }

    fn destroy(&mut self) -> Self::Leftover {
        if let Some(key) = self.key.take() {
            sched::lock().remove_object(key);
        }
        (self.reservation.take(), self.owner.take())
    }
}

impl Event {
    /// Creates an event that counts for the limit of `owner`.
    pub fn new(owner: &KRef<Process>) -> Result<KRef<Self>> {
        let reservation = Reservation::new(owner.resource_limit(), Resource::Events, 1)
            .ok_or(svc::LIMIT_REACHED)?;
        let mut event = Self::slab().allocate().ok_or(svc::OUT_OF_RESOURCE)?;
        event.reservation = Some(reservation);
        event.owner = Some(owner.clone());
        let key = sched::lock().create_object().ok_or(svc::OUT_OF_RESOURCE)?;
        event.key = Some(key);
        Ok(event.share())
    }

    /// Returns the name for waiting.
    pub fn key(&self) -> SyncKey {
        self.key.expect("the event is not set up")
    }

    #[doc(alias = "GetOwner")]
    pub fn owner(&self) -> &KRef<Process> {
        self.owner.as_ref().expect("the event is not set up")
    }

    pub fn signal(&self) {
        sched::lock().set_signaled(self.key(), true);
    }

    pub fn clear(&self) {
        sched::lock().set_signaled(self.key(), false);
    }

    /// Fails if the event is not signaled.
    pub fn reset(&self) -> Result {
        let mut scheduler = sched::lock();
        if !scheduler.is_signaled(self.key()) {
            return Err(svc::INVALID_STATE);
        }
        scheduler.set_signaled(self.key(), false);
        Ok(())
    }
}
