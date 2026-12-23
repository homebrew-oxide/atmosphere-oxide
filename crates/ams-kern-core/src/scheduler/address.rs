// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Locks, condition variables and address arbiters in the memory of a process.

use ams_results::{Result, svc};
use ams_svc::{ArbitrationType, Handle, SignalType};

use super::lock::LockKey;
use super::wait::{Wait, WaitGroup};
use super::{ProcessKey, Scheduler, ThreadKey, Timeout, Waiting};
use crate::arena::Index;

/// Access to the current process for operations that must be atomic with waiting.
///
/// The accesses return `None` if the process cannot access the address itself.
/// They must not block. The atomic ones also need cacheable memory. Other cores
/// must see a write after everything before it, and before everything after it.
pub trait UserMemory {
    fn read_u32(&mut self, address: u64) -> Option<u32>;

    fn read_u64(&mut self, address: u64) -> Option<u64>;

    fn write_u32(&mut self, address: u64, value: u32) -> Option<()>;

    /// Replaces zero with `if_zero` and sets the bits `mask` in any other value.
    /// Returns the old value.
    #[doc(alias = "UpdateLockAtomic")]
    fn update_lock(&mut self, address: u64, if_zero: u32, mask: u32) -> Option<u32>;

    /// Subtracts one from a value below `limit`. Returns the old value.
    #[doc(alias = "DecrementIfLessThanAtomic")]
    fn decrement_if_less(&mut self, address: u64, limit: i32) -> Option<i32>;

    /// Replaces the value if it is `expected`. Returns the old value.
    #[doc(alias = "UpdateIfEqualAtomic")]
    fn update_if_equal(&mut self, address: u64, expected: i32, new: i32) -> Option<i32>;

    /// Returns the thread behind a handle, which is not one of the pseudo
    /// handles. The thread must exist at least as long as `self`.
    fn thread(&mut self, handle: Handle) -> Option<ThreadKey>;
}

impl Scheduler {
    fn process_group(&self, group: fn(super::wait::ProcessKeyOrder) -> WaitGroup) -> WaitGroup {
        let process: Option<ProcessKey> = self.threads.at(self.current()).process;
        group(process.expect("the kernel has no user memory").into())
    }

    /// Gives a lock of the current thread to the next one. Returns the value for
    /// the lock word and the thread.
    fn pass_user_lock(&mut self, address: u64) -> (u32, Option<Index>) {
        let current = self.current();
        match self.remove_waiter_by_key(current, LockKey::User(address)) {
            Some(next) => {
                let mut value = self.threads.at(next.thread).lock_value;
                if next.has_waiters {
                    value |= Handle::WAIT_MASK;
                }
                (value, Some(next.thread))
            }
            None => (0, None),
        }
    }

    /// Releases a lock of a process and wakes the next owner.
    #[doc(alias = "SignalToAddress")]
    pub fn unlock_address(&mut self, user: &mut impl UserMemory, address: u64) -> Result {
        let (value, next) = self.pass_user_lock(address);
        let result = user
            .write_u32(address, value)
            .ok_or(svc::INVALID_CURRENT_MEMORY);
        if let Some(next) = next {
            self.end_wait(next, result);
        }
        result
    }

    /// Waits for a lock of a process.
    ///
    /// `owner` is what the thread saw in the lock word, and `value` replaces it
    /// when the thread gets the lock. If the word has changed, this returns
    /// [`Waiting::Done`].
    #[doc(alias = "WaitForAddress")]
    pub fn lock_address(
        &mut self,
        user: &mut impl UserMemory,
        owner: Handle,
        address: u64,
        value: u32,
    ) -> Result<Waiting> {
        let current = self.current();
        self.check_not_terminating(current)?;
        let word = user.read_u32(address).ok_or(svc::INVALID_CURRENT_MEMORY)?;
        if word != owner.0 | Handle::WAIT_MASK {
            return Ok(Waiting::Done);
        }
        let owner = user.thread(owner).ok_or(svc::INVALID_HANDLE)?;
        let owner = self.threads.locate(owner);
        let thread = self.threads.at_mut(current);
        thread.lock_key = LockKey::User(address);
        thread.lock_value = value;
        self.add_waiter(owner, current);
        Ok(self.begin_wait(Wait::UserLock, Timeout::Forever))
    }

    /// Wakes up to `count` threads that wait for a condition variable of the
    /// current process, or all if `count` is not positive.
    ///
    /// A thread whose lock is taken continues when it gets the lock.
    #[doc(alias = "KConditionVariable::Signal")]
    pub fn signal_condition_variable(&mut self, user: &mut impl UserMemory, key: u64, count: i32) {
        let group = self.process_group(WaitGroup::ConditionVariable);
        let mut woken = 0;
        while (count <= 0 || woken < count)
            && let Some(thread) = self.first_waiter(group, key)
        {
            self.dequeue(thread);
            self.reacquire_lock(user, thread);
            woken += 1;
        }
        if self.first_waiter(group, key).is_none() {
            // The thread that waits next sets this again, so an error does not
            // matter.
            let _ = user.write_u32(key, 0);
        }
    }

    fn reacquire_lock(&mut self, user: &mut impl UserMemory, index: Index) {
        let thread = self.threads.at(index);
        let LockKey::User(address) = thread.lock_key else {
            panic!("a condition variable needs a lock of the process");
        };
        let Some(tag) = user.update_lock(address, thread.lock_value, Handle::WAIT_MASK) else {
            return self.end_wait(index, Err(svc::INVALID_CURRENT_MEMORY));
        };
        if tag == Handle::INVALID.0 {
            return self.end_wait(index, Ok(()));
        }
        match user.thread(Handle(tag & !Handle::WAIT_MASK)) {
            Some(owner) => self.add_waiter(self.threads.locate(owner), index),
            None => self.end_wait(index, Err(svc::INVALID_STATE)),
        }
    }

    /// Releases a lock of the current thread and waits for a condition variable.
    /// When the wait ends without an error, the thread has the lock again.
    #[doc(alias = "KConditionVariable::Wait")]
    pub fn wait_condition_variable(
        &mut self,
        user: &mut impl UserMemory,
        lock: u64,
        key: u64,
        value: u32,
        timeout: Timeout,
    ) -> Result {
        let current = self.current();
        self.check_not_terminating(current)?;
        let group = self.process_group(WaitGroup::ConditionVariable);

        let (next_value, next) = self.pass_user_lock(lock);
        if let Some(next) = next {
            self.end_wait(next, Ok(()));
        }
        // Upstream ignores an error here, too. The lock word below decides.
        let _ = user.write_u32(key, 1);
        user.write_u32(lock, next_value)
            .ok_or(svc::INVALID_CURRENT_MEMORY)?;
        if timeout == Timeout::Poll {
            return Err(svc::TIMED_OUT);
        }

        let thread = self.threads.at_mut(current);
        thread.lock_key = LockKey::User(lock);
        thread.lock_value = value;
        self.enqueue(current, group, key);
        let _ = self.begin_wait(Wait::ConditionVariable, timeout);
        Ok(())
    }

    fn wake_address(&mut self, group: WaitGroup, address: u64, count: i32) {
        let mut woken = 0;
        while (count <= 0 || woken < count)
            && let Some(thread) = self.first_waiter(group, address)
        {
            self.dequeue(thread);
            self.end_wait(thread, Ok(()));
            woken += 1;
        }
    }

    /// Wakes up to `count` threads that wait for a change at an address of the
    /// current process, or all if `count` is not positive.
    #[doc(alias = "SignalToAddress")]
    pub fn signal_address(
        &mut self,
        user: &mut impl UserMemory,
        address: u64,
        kind: SignalType,
        value: i32,
        count: i32,
    ) -> Result {
        let group = self.process_group(WaitGroup::Address);
        let new_value = match kind {
            SignalType::SIGNAL => value,
            SignalType::SIGNAL_AND_INCREMENT_IF_EQUAL => {
                let new = value.wrapping_add(1);
                Self::expect_value(user.update_if_equal(address, value, new), value)?;
                value
            }
            SignalType::SIGNAL_AND_MODIFY_BY_WAITING_COUNT_IF_EQUAL => {
                self.value_after_signal(group, address, value, count)
            }
            _ => return Err(svc::INVALID_ENUM_VALUE),
        };
        if new_value != value {
            Self::expect_value(user.update_if_equal(address, value, new_value), value)?;
        } else if kind == SignalType::SIGNAL_AND_MODIFY_BY_WAITING_COUNT_IF_EQUAL {
            let read = user.read_u32(address).map(|value| value as i32);
            Self::expect_value(read, value)?;
        }
        self.wake_address(group, address, count);
        Ok(())
    }

    fn expect_value(read: Option<i32>, expected: i32) -> Result {
        match read {
            None => Err(svc::INVALID_CURRENT_MEMORY),
            Some(value) if value != expected => Err(svc::INVALID_STATE),
            Some(_) => Ok(()),
        }
    }

    /// Returns the value that tells the process whether threads still wait: one
    /// more without waiters, one less if the signal wakes all, and the same if
    /// some remain.
    fn value_after_signal(
        &mut self,
        group: WaitGroup,
        address: u64,
        value: i32,
        count: i32,
    ) -> i32 {
        let Some(first) = self.first_waiter(group, address) else {
            return value.wrapping_add(1);
        };
        let mut last = first;
        let mut others = 0;
        while count > 0 && others < count {
            let Some(next) = self.next_waiter(last) else {
                break;
            };
            last = next;
            others += 1;
        }
        if count <= 0 || others < count {
            value.wrapping_sub(1)
        } else {
            value
        }
    }

    /// Waits for a change at an address of the current process, if its value
    /// still is as described.
    #[doc(alias = "KAddressArbiter::WaitForAddress")]
    pub fn wait_address(
        &mut self,
        user: &mut impl UserMemory,
        address: u64,
        kind: ArbitrationType,
        value: i64,
        timeout: Timeout,
    ) -> Result {
        let current = self.current();
        self.check_not_terminating(current)?;
        let group = self.process_group(WaitGroup::Address);

        let value_32 = value as i32;
        let is_expected = match kind {
            ArbitrationType::WAIT_IF_LESS_THAN => user
                .read_u32(address)
                .map(|current| (current as i32) < value_32),
            ArbitrationType::DECREMENT_AND_WAIT_IF_LESS_THAN => user
                .decrement_if_less(address, value_32)
                .map(|current| current < value_32),
            ArbitrationType::WAIT_IF_EQUAL => user
                .read_u32(address)
                .map(|current| current as i32 == value_32),
            ArbitrationType::WAIT_IF_EQUAL_64 => user
                .read_u64(address)
                .map(|current| current as i64 == value),
            _ => return Err(svc::INVALID_ENUM_VALUE),
        };
        if !is_expected.ok_or(svc::INVALID_CURRENT_MEMORY)? {
            return Err(svc::INVALID_STATE);
        }
        if timeout == Timeout::Poll {
            return Err(svc::TIMED_OUT);
        }

        self.enqueue(current, group, address);
        let _ = self.begin_wait(Wait::Address, timeout);
        Ok(())
    }
}
