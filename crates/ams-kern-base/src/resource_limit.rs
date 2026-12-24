// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Limits for the resources that a group of processes uses.

use core::sync::atomic::AtomicBool;
use core::sync::atomic::Ordering::Relaxed;

use ams_kern_arch::timer;
use ams_kern_core::resource::{Accounts, Reserve, Resource};
use ams_kern_core::scheduler::Timeout;
use ams_svc::Result;

use crate::mutex::{LightCondvar, LightMutex};
use crate::slab::{KRef, Kind, Object, Slab};
use crate::thread;

/// How long a thread waits for resources that are about to be free, in ticks.
/// This is ten seconds.
const DEFAULT_TIMEOUT: i64 = 10 * ams_svc::TICKS_PER_SECOND;

fn default_timeout() -> Timeout {
    Timeout::At(timer::tick() + DEFAULT_TIMEOUT)
}

/// Resources that several processes share up to a limit.
///
/// Its lock can be taken while any other [`LightMutex`] is held.
#[derive(Debug)]
#[doc(alias = "KResourceLimit")]
pub struct ResourceLimit {
    state: LightMutex<State>,
    released: LightCondvar,
}

#[derive(Debug)]
struct State {
    accounts: Accounts,
    waiters: u32,
}

impl State {
    const EMPTY: Self = Self {
        accounts: Accounts::new(),
        waiters: 0,
    };
}

impl Object for ResourceLimit {
    const KIND: Kind = Kind::ResourceLimit;
    const EMPTY: Self = Self {
        state: LightMutex::new(State::EMPTY),
        released: LightCondvar::new(),
    };
    type Leftover = ();

    fn slab() -> &'static Slab<Self> {
        static SLAB: Slab<ResourceLimit> = Slab::new();
        &SLAB
    }

    fn destroy(&mut self) {
        *self.state.get_mut() = State::EMPTY;
    }
}

impl ResourceLimit {
    /// Returns a copy of all numbers.
    pub fn accounts(&self) -> Accounts {
        self.state.lock().accounts.clone()
    }

    #[doc(alias = "SetLimitValue")]
    pub fn set_limit(&self, which: Resource, value: i64) -> Result {
        self.state.lock().accounts.set_limit(which, value)
    }

    /// Adds something that is in use to the limit.
    pub fn add(&self, which: Resource, value: i64) {
        self.state.lock().accounts.add(which, value);
    }

    /// Uses a resource. If enough of it will be free soon, this waits for it, but
    /// not longer than ten seconds. Returns whether there was enough.
    ///
    /// The caller has to call [`ResourceLimit::release`]. A [`Reservation`] does
    /// that itself.
    #[must_use]
    pub fn reserve(&self, which: Resource, value: i64) -> bool {
        // Reading the timer takes longer than the rest.
        self.reserve_until(which, value, Timeout::Poll)
            || self.reserve_until(which, value, default_timeout())
    }

    #[must_use]
    pub fn reserve_until(&self, which: Resource, value: i64, timeout: Timeout) -> bool {
        let mut state = self.state.lock();
        loop {
            match state.accounts.reserve(which, value) {
                Reserve::Done => return true,
                Reserve::Full => return false,
                Reserve::Wait => {}
            }
            let is_over = match timeout {
                Timeout::Poll => true,
                Timeout::At(tick) => timer::tick() >= tick,
                Timeout::Forever => false,
            };
            if is_over {
                return false;
            }
            state.waiters += 1;
            state = self.released.wait(state, timeout, false);
            state.waiters -= 1;
            if thread::current().status().is_termination_requested() {
                return false;
            }
        }
    }

    pub fn release(&self, which: Resource, value: i64) {
        self.release_with_hint(which, value, value);
    }

    /// Announces that `hint` of a resource will be free soon, and releases
    /// `value` of what is in use. Everything has to be announced at some time, at
    /// the latest when it is released.
    pub fn release_with_hint(&self, which: Resource, value: i64, hint: i64) {
        let mut state = self.state.lock();
        state.accounts.release(which, value, hint);
        if state.waiters != 0 {
            self.released.notify_all();
        }
    }
}

/// Some of a resource that is released when this is dropped.
///
/// That can block, so it cannot happen with a lock of the scheduler or a spin
/// lock.
#[derive(Debug)]
#[doc(alias = "KScopedResourceReservation")]
#[must_use = "the resource is released when this is dropped"]
pub struct Reservation {
    limit: KRef<ResourceLimit>,
    which: Resource,
    value: i64,
    is_announced: AtomicBool,
}

impl Reservation {
    /// Returns `None` if there is not enough, see [`ResourceLimit::reserve`]. Zero
    /// is always enough.
    pub fn new(limit: &KRef<ResourceLimit>, which: Resource, value: i64) -> Option<Self> {
        (value == 0 || limit.reserve(which, value)).then(|| Self::adopt(limit, which, value))
    }

    /// Adds something to the limit that is already in use.
    pub fn with_new_limit(limit: &KRef<ResourceLimit>, which: Resource, value: i64) -> Self {
        limit.add(which, value);
        Self::adopt(limit, which, value)
    }

    fn adopt(limit: &KRef<ResourceLimit>, which: Resource, value: i64) -> Self {
        Self {
            limit: limit.clone(),
            which,
            value,
            is_announced: AtomicBool::new(false),
        }
    }

    /// Waits until `timeout` at most.
    pub fn new_until(
        limit: &KRef<ResourceLimit>,
        which: Resource,
        value: i64,
        timeout: Timeout,
    ) -> Option<Self> {
        (value == 0 || limit.reserve_until(which, value, timeout))
            .then(|| Self::adopt(limit, which, value))
    }

    pub fn value(&self) -> i64 {
        self.value
    }

    /// Lets others wait for the resource, because this will be dropped soon.
    pub fn announce_release(&self) {
        if !self.is_announced.swap(true, Relaxed) {
            self.limit.release_with_hint(self.which, 0, self.value);
        }
    }

    /// Keeps the resource in use. The caller has to release it.
    #[doc(alias = "Commit")]
    pub fn commit(mut self) {
        assert!(!*self.is_announced.get_mut());
        self.value = 0;
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if self.value != 0 {
            let is_announced = *self.is_announced.get_mut();
            let hint = if is_announced { 0 } else { self.value };
            self.limit.release_with_hint(self.which, self.value, hint);
        }
    }
}
