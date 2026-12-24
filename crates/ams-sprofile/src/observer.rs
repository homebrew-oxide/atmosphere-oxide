// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::sync::Arc;
use alloc::vec::Vec;

use ams_os::sync::Mutex;
use ams_os::{ClearMode, SystemEvent};
use ams_results::{Result, sprofile};
use ams_sf::OutCopyHandle;

use crate::IProfileUpdateObserver;
use crate::server::Profiles;
use crate::types::HashKey;

const MAX_PROFILES: usize = 4;
pub(crate) const MAX_OBSERVERS: usize = 10;

/// The profiles that a client observes.
struct Subscriptions {
    event: SystemEvent,
    profiles: Mutex<Vec<HashKey>>,
}

/// The observers of all clients.
#[doc(alias = "ProfileUpdateObserverManager")]
pub(crate) struct Observers(Mutex<Vec<Arc<Subscriptions>>>);

impl Observers {
    pub const fn new() -> Self {
        Self(Mutex::new(Vec::new()))
    }

    #[doc(alias = "OpenObserver")]
    pub fn open(&self, owner: &'static Profiles) -> Result<Observer> {
        let mut observers = self.0.lock();
        if observers.len() >= MAX_OBSERVERS {
            return Err(sprofile::MAX_OBSERVERS);
        }
        let subscriptions = Arc::new(Subscriptions {
            event: SystemEvent::create(ClearMode::Manual, true)?,
            profiles: Mutex::new(Vec::new()),
        });
        observers.push(subscriptions.clone());
        Ok(Observer {
            owner,
            subscriptions,
        })
    }

    #[doc(alias = "OnUpdate")]
    pub fn notify(&self, profile: HashKey) {
        for observer in self.0.lock().iter() {
            if observer.profiles.lock().contains(&profile) {
                observer.event.signal();
            }
        }
    }
}

/// Tells one client about new profiles.
#[doc(alias("ProfileUpdateObserverImpl", "AutoUnregisterObserver"))]
pub(crate) struct Observer {
    owner: &'static Profiles,
    subscriptions: Arc<Subscriptions>,
}

impl Drop for Observer {
    #[doc(alias = "CloseObserver")]
    fn drop(&mut self) {
        let mut observers = self.owner.observers.0.lock();
        observers.retain(|observer| !Arc::ptr_eq(observer, &self.subscriptions));
    }
}

impl IProfileUpdateObserver for Observer {
    fn subscribe(&self, profile: HashKey) -> Result {
        let mut profiles = self.subscriptions.profiles.lock();
        if profiles.len() >= MAX_PROFILES {
            return Err(sprofile::MAX_LISTENERS);
        }
        if profiles.contains(&profile) {
            return Err(sprofile::ALREADY_LISTENING);
        }
        profiles.push(profile);
        Ok(())
    }

    fn unsubscribe(&self, profile: HashKey) -> Result {
        let mut profiles = self.subscriptions.profiles.lock();
        let mut positions = profiles.iter();
        let index = positions
            .position(|&observed| observed == profile)
            .ok_or(sprofile::NOT_LISTENING)?;
        profiles.swap_remove(index);
        Ok(())
    }

    fn update_event(&self) -> Result<OutCopyHandle> {
        let SystemEvent::Kernel(event) = &self.subscriptions.event else {
            return Ok(OutCopyHandle::NONE);
        };
        let handle = event.readable();
        Ok(handle.map_or(OutCopyHandle::NONE, OutCopyHandle::Kept))
    }
}
