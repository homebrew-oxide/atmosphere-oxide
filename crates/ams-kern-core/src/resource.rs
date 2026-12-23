// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The accounts of a resource limit.

use ams_results::{Error, Result, svc};
use ams_svc::LimitableResource;

/// A resource that processes can only use up to a limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resource {
    PhysicalMemory,
    Threads,
    Events,
    TransferMemories,
    Sessions,
}

impl Resource {
    pub const COUNT: usize = LimitableResource::COUNT;
}

impl TryFrom<LimitableResource> for Resource {
    type Error = Error;

    #[doc(alias = "IsValidLimitableResource")]
    fn try_from(resource: LimitableResource) -> Result<Self> {
        Ok(match resource {
            LimitableResource::PHYSICAL_MEMORY_MAX => Self::PhysicalMemory,
            LimitableResource::THREAD_COUNT_MAX => Self::Threads,
            LimitableResource::EVENT_COUNT_MAX => Self::Events,
            LimitableResource::TRANSFER_MEMORY_COUNT_MAX => Self::TransferMemories,
            LimitableResource::SESSION_COUNT_MAX => Self::Sessions,
            _ => return Err(svc::INVALID_ENUM_VALUE),
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Account {
    limit: i64,
    current: i64,
    /// What `current` will be when the objects that are being destroyed are gone.
    hint: i64,
    peak: i64,
}

/// What a request for a resource has led to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reserve {
    Done,
    /// Enough will be free soon.
    Wait,
    Full,
}

/// How much of every resource may be used and is used.
#[derive(Clone, Debug, Default)]
pub struct Accounts([Account; Resource::COUNT]);

impl Accounts {
    pub const fn new() -> Self {
        const EMPTY: Account = Account {
            limit: 0,
            current: 0,
            hint: 0,
            peak: 0,
        };
        Self([EMPTY; Resource::COUNT])
    }

    #[doc(alias = "GetLimitValue")]
    pub const fn limit(&self, which: Resource) -> i64 {
        self.0[which as usize].limit
    }

    #[doc(alias = "GetCurrentValue")]
    pub const fn current(&self, which: Resource) -> i64 {
        self.0[which as usize].current
    }

    #[doc(alias = "GetPeakValue")]
    pub const fn peak(&self, which: Resource) -> i64 {
        self.0[which as usize].peak
    }

    #[doc(alias = "GetFreeValue")]
    pub const fn free(&self, which: Resource) -> i64 {
        let account = &self.0[which as usize];
        account.limit - account.current
    }

    /// Also starts a new peak.
    #[doc(alias = "SetLimitValue")]
    pub fn set_limit(&mut self, which: Resource, value: i64) -> Result {
        let account = &mut self.0[which as usize];
        if account.current > value {
            return Err(svc::INVALID_STATE);
        }
        account.limit = value;
        account.peak = account.current;
        Ok(())
    }

    /// Adds something that is in use to the limit.
    ///
    /// # Panics
    ///
    /// Panics if `value` is not positive or too large.
    pub fn add(&mut self, which: Resource, value: i64) {
        assert!(value > 0);
        let account = &mut self.0[which as usize];
        let add = |old: i64| old.checked_add(value).expect("a limit is too large");
        account.limit = add(account.limit);
        account.current = add(account.current);
        account.hint = add(account.hint);
        account.peak = account.peak.max(account.current);
    }

    pub fn reserve(&mut self, which: Resource, value: i64) -> Reserve {
        let account = &mut self.0[which as usize];
        if account.hint >= account.limit || value <= 0 {
            return Reserve::Full;
        }
        let Some(current) = account.current.checked_add(value) else {
            return Reserve::Full;
        };
        if current <= account.limit {
            account.current = current;
            account.hint += value;
            account.peak = account.peak.max(current);
            Reserve::Done
        } else if account.hint + value <= account.limit {
            Reserve::Wait
        } else {
            Reserve::Full
        }
    }

    /// Returns `value` to the limit. `hint` is the part of it that was not
    /// announced before by a call with `value` zero.
    pub fn release(&mut self, which: Resource, value: i64, hint: i64) {
        let account = &mut self.0[which as usize];
        assert!(value <= account.current && hint <= account.hint);
        account.current -= value;
        account.hint -= hint;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_wait_for_what_is_announced() {
        let mut accounts = Accounts::new();
        let threads = Resource::Threads;
        accounts.set_limit(threads, 10).unwrap();
        assert_eq!(accounts.reserve(threads, 8), Reserve::Done);
        assert_eq!(accounts.reserve(threads, 3), Reserve::Full);
        accounts.release(threads, 0, 4);
        assert_eq!(accounts.reserve(threads, 3), Reserve::Wait);
        assert_eq!(accounts.reserve(threads, 7), Reserve::Full);
        accounts.release(threads, 4, 0);
        assert_eq!(accounts.reserve(threads, 3), Reserve::Done);
        assert_eq!((accounts.current(threads), accounts.peak(threads)), (7, 8));
        assert_eq!(accounts.free(threads), 3);
        assert_eq!(accounts.reserve(threads, i64::MAX), Reserve::Full);
        assert_eq!(accounts.reserve(threads, 0), Reserve::Full);
        assert_eq!(accounts.current(Resource::Sessions), 0);
    }

    #[test]
    fn limits_stay_above_the_use() {
        let mut accounts = Accounts::new();
        let memory = Resource::PhysicalMemory;
        accounts.add(memory, 0x5000);
        assert_eq!(accounts.set_limit(memory, 0x4000), Err(svc::INVALID_STATE));
        accounts.set_limit(memory, 0x5000).unwrap();
        accounts.release(memory, 0x1000, 0x1000);
        accounts.set_limit(memory, 0x4000).unwrap();
        assert_eq!(accounts.peak(memory), 0x4000);
        let which = LimitableResource(5);
        assert_eq!(Resource::try_from(which), Err(svc::INVALID_ENUM_VALUE));
    }
}
