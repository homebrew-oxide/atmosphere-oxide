// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_os::{ClearMode, KernelEvent, Mutex, expect_success};
use ams_results::{Result, fatal};
use ams_svc_user::Handle;

#[doc(alias = "NumFatalEvents")]
const EVENT_COUNT: usize = 3;

/// The events that tell other programs about a crash.
#[doc(alias = "FatalEventManager")]
#[derive(Debug)]
pub struct Events {
    events: [KernelEvent; EVENT_COUNT],
    used: Mutex<usize>,
}

impl Events {
    /// # Panics
    ///
    /// Panics if the kernel has no more events.
    pub fn create() -> Self {
        let create = |_| expect_success(KernelEvent::create(ClearMode::Auto));
        Self {
            events: core::array::from_fn(create),
            used: Mutex::new(0),
        }
    }

    /// Returns the readable end of an event that nobody got before.
    #[doc(alias = "GetEvent")]
    pub fn take(&self) -> Result<Handle> {
        let mut used = self.used.lock();
        let event = self.events.get(*used).ok_or(fatal::TOO_MANY_EVENTS)?;
        *used += 1;
        Ok(event.readable().expect("the event has both ends"))
    }

    #[doc(alias = "SignalEvents")]
    pub fn signal(&self) {
        self.events.iter().for_each(KernelEvent::signal);
    }
}
