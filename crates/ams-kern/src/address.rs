// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Waiting for values in the memory of the current process. Locks, condition
//! variables and barriers of processes build on this.

use ams_kern_arch::{cpu, user};
use ams_kern_base::slab::{KRef, KeptRef};
use ams_kern_base::{sched, thread as control};
use ams_kern_core::address::ProcessAddress;
use ams_kern_core::scheduler::{ThreadKey, Timeout, UserMemory, Waiting};
use ams_results::Result;
use ams_svc::{ArbitrationType, Handle, SignalType};

use crate::current;
use crate::process::Process;
use crate::thread::Thread;

/// The memory and handles of the current process.
struct CurrentProcess {
    process: KeptRef<Process>,
    /// The thread that was found last. It is valid at least until the scheduler is
    /// unlocked, and this keeps the owner of a lock while the current thread waits
    /// for it.
    thread: Option<KRef<Thread>>,
}

impl CurrentProcess {
    fn new() -> Self {
        Self {
            process: current::process(),
            thread: None,
        }
    }
}

impl UserMemory for CurrentProcess {
    fn read_u32(&mut self, address: u64) -> Option<u32> {
        user::read(ProcessAddress::new(address)).ok()
    }

    fn read_u64(&mut self, address: u64) -> Option<u64> {
        user::read(ProcessAddress::new(address)).ok()
    }

    fn write_u32(&mut self, address: u64, value: u32) -> Option<()> {
        cpu::order_data();
        let result = user::write(ProcessAddress::new(address), &value).ok();
        cpu::order_data();
        result
    }

    fn update_lock(&mut self, address: u64, if_zero: u32, mask: u32) -> Option<u32> {
        user::update_lock(ProcessAddress::new(address), if_zero, mask).ok()
    }

    fn decrement_if_less(&mut self, address: u64, limit: i32) -> Option<i32> {
        user::decrement_if_less(ProcessAddress::new(address), limit).ok()
    }

    fn update_if_equal(&mut self, address: u64, expected: i32, new: i32) -> Option<i32> {
        user::update_if_equal(ProcessAddress::new(address), expected, new).ok()
    }

    fn thread(&mut self, handle: Handle) -> Option<ThreadKey> {
        let thread: KRef<Thread> = self.process.get_without_pseudo_handle(handle).ok()?;
        Some(self.thread.insert(thread).key())
    }
}

/// Returns how the wait of the current thread has ended.
fn wait_result() -> Result {
    control::current().status().wait_result()
}

/// Waits for a lock. `owner` is the handle that the thread saw in the lock, and
/// `value` replaces it when the thread gets the lock. This returns at once if the
/// lock has changed.
#[doc(alias = "KConditionVariable::WaitForAddress")]
pub fn lock(owner: Handle, address: u64, value: u32) -> Result {
    let mut process = CurrentProcess::new();
    let waiting = sched::lock().lock_address(&mut process, owner, address, value)?;
    match waiting {
        Waiting::Done => Ok(()),
        Waiting::Parked => wait_result(),
    }
}

/// Gives a lock to the next thread.
#[doc(alias = "KConditionVariable::SignalToAddress")]
pub fn unlock(address: u64) -> Result {
    let mut process = CurrentProcess::new();
    sched::lock().unlock_address(&mut process, address)
}

/// Releases a lock and waits for a condition variable. If this succeeds, the
/// thread has the lock again, with `value` in it.
#[doc(alias = "KConditionVariable::Wait")]
pub fn wait_condition_variable(lock: u64, key: u64, value: u32, timeout: Timeout) -> Result {
    let mut process = CurrentProcess::new();
    sched::lock().wait_condition_variable(&mut process, lock, key, value, timeout)?;
    wait_result()
}

/// Wakes up to `count` threads that wait for a condition variable, or all if
/// `count` is not positive.
#[doc(alias = "KConditionVariable::Signal")]
pub fn signal_condition_variable(key: u64, count: i32) {
    let mut process = CurrentProcess::new();
    sched::lock().signal_condition_variable(&mut process, key, count);
}

/// Waits until another thread signals the address, if its value is as described.
#[doc(alias = "KAddressArbiter::WaitForAddress")]
pub fn wait(address: u64, kind: ArbitrationType, value: i64, timeout: Timeout) -> Result {
    let mut process = CurrentProcess::new();
    sched::lock().wait_address(&mut process, address, kind, value, timeout)?;
    wait_result()
}

/// Wakes up to `count` threads that wait for the address, or all if `count` is not
/// positive.
#[doc(alias = "KAddressArbiter::SignalToAddress")]
pub fn signal(address: u64, kind: SignalType, value: i32, count: i32) -> Result {
    let mut process = CurrentProcess::new();
    sched::lock().signal_address(&mut process, address, kind, value, count)
}
