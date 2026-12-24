// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Locks whose owner inherits the priority of its waiters.
//!
//! A lock has an entry here only while a thread waits for it. Without waiters,
//! the owner is only known to the word of the lock: a [`LightLock`] in the
//! kernel, or memory of the process.

use core::sync::atomic::AtomicU32;
use core::sync::atomic::Ordering::{Acquire, Relaxed, Release};

use ams_results::Result;

use super::wait::{Wait, WaitGroup, WaitKey, WaiterNodes};
use super::{ProcessKey, Scheduler, ThreadKey, Timeout, Waiting};
use crate::arena::{Index, Link};
use crate::cpu::Priority;
use crate::tree::Tree;

/// What a thread waits for, as seen by the owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LockKey {
    /// The address of a lock word in the process of the owner.
    User(u64),
    /// The address of a [`LightLock`].
    Kernel(u64),
    /// The right to handle an exception of a process.
    Exception(ProcessKey),
}

impl LockKey {
    /// Returns true for locks that a thread must release even if it is
    /// suspended.
    const fn is_kernel(self) -> bool {
        matches!(self, Self::Kernel(_))
    }
}

/// A lock for which at least one thread waits.
#[derive(Debug)]
#[doc(alias = "LockWithPriorityInheritanceInfo")]
pub struct HeldLock {
    key: LockKey,
    owner: Index,
    waiters: Tree,
    waiter_count: u32,
    /// The neighbors in the list of the owner.
    prev: Link,
    next: Link,
}

impl HeldLock {
    pub(super) fn owner(&self) -> Index {
        self.owner
    }
}

/// A lock on which threads sleep.
///
/// This is only the algorithm. The kernel has a type around it that protects a
/// value.
#[derive(Debug)]
#[doc(alias = "KLightLock")]
pub struct LightLock {
    /// The key of the owner, with [`ThreadKey::SPARE_BIT`] if threads wait.
    tag: AtomicU32,
}

const HAS_WAITERS: u32 = ThreadKey::SPARE_BIT;

/// The tag that a lock had when a thread did not get it.
#[derive(Clone, Copy, Debug)]
pub struct Contended(u32);

impl LightLock {
    pub const fn new() -> Self {
        Self {
            tag: AtomicU32::new(0),
        }
    }

    /// Takes the lock, or marks it as contended if another thread has it. Then
    /// [`Scheduler::wait_light_lock`] comes next.
    pub fn try_lock(&self, current: ThreadKey) -> Result<(), Contended> {
        let mut old = self.tag.load(Relaxed);
        loop {
            let new = if old == 0 {
                current.to_raw()
            } else {
                old | HAS_WAITERS
            };
            match self.tag.compare_exchange_weak(old, new, Acquire, Relaxed) {
                Ok(0) => return Ok(()),
                Ok(_) => return Err(Contended(new)),
                Err(tag) => old = tag,
            }
        }
    }

    /// Releases the lock if no thread waits. Otherwise returns false, and
    /// [`Scheduler::release_light_lock`] has to do it.
    pub fn try_unlock(&self, current: ThreadKey) -> bool {
        self.tag
            .compare_exchange(current.to_raw(), 0, Release, Relaxed)
            .is_ok()
    }

    pub fn is_locked(&self) -> bool {
        self.tag.load(Relaxed) != 0
    }

    #[doc(alias = "IsLockedByCurrentThread")]
    pub fn is_locked_by(&self, thread: ThreadKey) -> bool {
        self.tag.load(Relaxed) & !HAS_WAITERS == thread.to_raw()
    }

    fn key(&self) -> LockKey {
        LockKey::Kernel(core::ptr::from_ref(self).addr() as u64)
    }
}

impl Default for LightLock {
    fn default() -> Self {
        Self::new()
    }
}

/// The next owner of a lock.
#[derive(Clone, Copy, Debug)]
pub(super) struct NextOwner {
    pub thread: Index,
    pub has_waiters: bool,
}

impl Scheduler {
    /// Waits for a lock that another thread had.
    ///
    /// If this returns [`Waiting::Parked`], the current thread owns the lock
    /// when it continues. Otherwise the owner changed, and the thread has to try
    /// again.
    #[doc(alias = "LockSlowPath")]
    pub fn wait_light_lock(&mut self, lock: &LightLock, seen: Contended) -> Waiting {
        if lock.tag.load(Relaxed) != seen.0 {
            return Waiting::Done;
        }
        let owner = ThreadKey::from_raw(seen.0).expect("a contended lock has an owner");
        let owner = self.threads.locate(owner);
        let current = self.current();
        self.threads.at_mut(current).lock_key = lock.key();
        self.add_waiter(owner, current);
        let parked = self.begin_wait(Wait::KernelLock, Timeout::Forever);
        if !self.threads.at(owner).suspension().is_empty() {
            self.continue_if_needed(owner);
        }
        parked
    }

    /// Releases a lock of the current thread that others wait for.
    #[doc(alias = "UnlockSlowPath")]
    pub fn release_light_lock(&mut self, lock: &LightLock) {
        let current = self.current();
        assert!(lock.is_locked_by(self.threads.id(current)));
        let mut tag = 0;
        if let Some(next) = self.remove_waiter_by_key(current, lock.key()) {
            tag = self.threads.id(next.thread).to_raw();
            if next.has_waiters {
                tag |= HAS_WAITERS;
            }
            self.end_wait(next.thread, Ok(()));
            if !self.threads.at(next.thread).suspension().is_empty() {
                self.continue_if_needed(next.thread);
            }
        }
        // The thread may have continued only to release this lock.
        if !self.threads.at(current).suspension().is_empty() {
            self.try_suspend(current);
        }
        lock.tag.store(tag, Release);
    }

    /// Makes the current thread the one that handles exceptions of its process.
    ///
    /// Returns an error if it has to terminate, and [`Waiting::Parked`] if
    /// another thread handles one. When the wait ends without an error, the
    /// current thread is next.
    #[doc(alias = "EnterUserException")]
    pub fn enter_user_exception(&mut self, process: ProcessKey) -> Result<Waiting> {
        let current = self.current();
        self.check_not_terminating(current)?;
        let slot = self.processes.locate(process);
        let Some(owner) = self.processes.at(slot).exception_thread else {
            self.processes.at_mut(slot).exception_thread = Some(current);
            self.is_update_needed = true;
            return Ok(Waiting::Done);
        };
        self.threads.at_mut(current).lock_key = LockKey::Exception(process);
        self.add_waiter(owner, current);
        Ok(self.begin_wait(Wait::UserException(process), Timeout::Forever))
    }

    /// Lets the next thread handle an exception, if `thread` did it until now.
    #[doc(alias = "ReleaseUserException")]
    pub fn release_user_exception(&mut self, process: ProcessKey, thread: ThreadKey) -> bool {
        let index = self.threads.locate(thread);
        let slot = self.processes.locate(process);
        if self.processes.at(slot).exception_thread != Some(index) {
            return false;
        }
        self.processes.at_mut(slot).exception_thread = None;
        if let Some(next) = self.remove_waiter_by_key(index, LockKey::Exception(process)) {
            self.end_wait(next.thread, Ok(()));
        }
        self.is_update_needed = true;
        true
    }

    #[doc(alias = "GetExceptionThread")]
    pub fn exception_thread(&self, process: ProcessKey) -> Option<ThreadKey> {
        let process = self.processes.at(self.processes.locate(process));
        process.exception_thread.map(|index| self.threads.id(index))
    }

    pub(super) fn held_locks(&self, owner: Index) -> impl Iterator<Item = Index> {
        let first = self.threads.at(owner).first_held_lock.get();
        core::iter::successors(first, |&lock| self.locks.at(lock).next.get())
    }

    fn find_held_lock(&self, owner: Index, key: LockKey) -> Option<Index> {
        self.held_locks(owner)
            .find(|&lock| self.locks.at(lock).key == key)
    }

    fn link_held_lock(&mut self, owner: Index, lock: Index) {
        let first =
            core::mem::replace(&mut self.threads.at_mut(owner).first_held_lock, lock.into());
        if let Some(first) = first.get() {
            self.locks.at_mut(first).prev = lock.into();
        }
        let entry = self.locks.at_mut(lock);
        entry.owner = owner;
        entry.prev = Link::NONE;
        entry.next = first;
    }

    fn unlink_held_lock(&mut self, lock: Index) {
        let HeldLock {
            owner, prev, next, ..
        } = *self.locks.at(lock);
        match prev.get() {
            Some(prev) => self.locks.at_mut(prev).next = next,
            None => self.threads.at_mut(owner).first_held_lock = next,
        }
        if let Some(next) = next.get() {
            self.locks.at_mut(next).prev = prev;
        }
    }

    fn insert_waiter(&mut self, lock: Index, waiter: Index) {
        let sequence = self.next_sequence();
        let weight = self.weight();
        let thread = self.threads.at_mut(waiter);
        assert!(!thread.is_queued && thread.waiting_lock.get().is_none());
        thread.waiting_lock = lock.into();
        thread.wait_key = WaitKey::for_lock(thread.priority, sequence);
        let entry = self.locks.at_mut(lock);
        entry.waiter_count += 1;
        entry
            .waiters
            .insert(&mut WaiterNodes(&mut self.threads), waiter, weight);
    }

    /// Returns whether the lock has other waiters.
    fn extract_waiter(&mut self, lock: Index, waiter: Index) -> bool {
        let entry = self.locks.at_mut(lock);
        entry
            .waiters
            .remove(&mut WaiterNodes(&mut self.threads), waiter);
        entry.waiter_count -= 1;
        self.threads.at_mut(waiter).waiting_lock = Link::NONE;
        !entry.waiters.is_empty()
    }

    fn first_lock_waiter(&mut self, lock: Index) -> Index {
        let nodes = WaiterNodes(&mut self.threads);
        let first = self.locks.at(lock).waiters.first(&nodes);
        first.expect("a held lock has waiters")
    }

    // This is at the end of the deepest calls, where a function more costs too much
    // of the stack.
    #[inline(always)]
    fn add_waiter_only(&mut self, owner: Index, waiter: Index) {
        let key = self.threads.at(waiter).lock_key;
        if key.is_kernel() {
            self.threads.at_mut(owner).kernel_waiters += 1;
            self.is_update_needed = true;
        }
        let lock = self.find_held_lock(owner, key).unwrap_or_else(|| {
            let lock = HeldLock {
                key,
                owner,
                waiters: Tree::new(),
                waiter_count: 0,
                prev: Link::NONE,
                next: Link::NONE,
            };
            let lock = self
                .locks
                .insert(lock)
                .expect("there is a lock for each thread");
            self.link_held_lock(owner, lock);
            lock
        });
        self.insert_waiter(lock, waiter);
    }

    fn remove_waiter_only(&mut self, owner: Index, waiter: Index) {
        let thread = self.threads.at(waiter);
        let lock = thread.waiting_lock.get().expect("thread waits for no lock");
        if thread.lock_key.is_kernel() {
            self.threads.at_mut(owner).kernel_waiters -= 1;
            self.is_update_needed = true;
        }
        if !self.extract_waiter(lock, waiter) {
            self.unlink_held_lock(lock);
            self.locks.remove(lock);
        }
    }

    /// Makes `waiter` wait for its lock key, which `owner` has.
    #[doc(alias = "AddWaiter")]
    pub(super) fn add_waiter(&mut self, owner: Index, waiter: Index) {
        self.add_waiter_only(owner, waiter);
        if self.threads.at(waiter).priority < self.threads.at(owner).priority {
            self.restore_priority(owner);
        }
    }

    #[doc(alias = "RemoveWaiter")]
    pub(super) fn remove_waiter(&mut self, owner: Index, waiter: Index) {
        self.remove_waiter_only(owner, waiter);
        self.restore_priority_after(owner, waiter);
    }

    /// Restores the priority of `owner` if it may come from `waiter`, which does
    /// not wait for it anymore.
    fn restore_priority_after(&mut self, owner: Index, waiter: Index) {
        let thread = self.threads.at(owner);
        if thread.priority == self.threads.at(waiter).priority
            && thread.priority < thread.base_priority
        {
            self.restore_priority(owner);
        }
    }

    /// Gives a lock to its most important waiter, which inherits the others.
    /// Returns `None` if there is no waiter.
    #[doc(alias = "RemoveWaiterByKey")]
    // For the same reason as `add_waiter_only`.
    #[inline(always)]
    pub(super) fn remove_waiter_by_key(&mut self, owner: Index, key: LockKey) -> Option<NextOwner> {
        let lock = self.find_held_lock(owner, key)?;
        self.unlink_held_lock(lock);
        if key.is_kernel() {
            let count = self.locks.at(lock).waiter_count;
            self.threads.at_mut(owner).kernel_waiters -= count;
            self.is_update_needed = true;
        }

        let next = self.first_lock_waiter(lock);
        let has_waiters = self.extract_waiter(lock, next);
        if has_waiters {
            self.link_held_lock(next, lock);
            if key.is_kernel() {
                let count = self.locks.at(lock).waiter_count;
                self.threads.at_mut(next).kernel_waiters += count;
            }
        } else {
            self.locks.remove(lock);
        }

        // The next owner was the most important waiter, so it inherits nothing.
        self.restore_priority_after(owner, next);
        Some(NextOwner {
            thread: next,
            has_waiters,
        })
    }

    /// Gives a thread the priority of its most important waiter, and passes that
    /// on to the threads for which it waits.
    #[doc(alias = "RestorePriority")]
    pub(super) fn restore_priority(&mut self, thread: Index) {
        let mut next = Some(thread);
        while let Some(index) = next {
            let mut priority = self.threads.at(index).base_priority;
            let mut link = self.threads.at(index).first_held_lock;
            while let Some(lock) = link.get() {
                let waiter = self.first_lock_waiter(lock);
                priority = priority.min(self.threads.at(waiter).priority);
                link = self.locks.at(lock).next;
            }
            if priority == self.threads.at(index).priority {
                return;
            }

            // The position among waiters depends on the priority.
            let lock = self.threads.at(index).waiting_lock.get();
            let owner = lock.map(|lock| self.locks.at(lock).owner);
            let old = self.threads.at(index).priority;
            if let Some(owner) = owner {
                self.remove_waiter_only(owner, index);
            }
            self.requeue(index, priority);
            if let Some(owner) = owner {
                self.add_waiter_only(owner, index);
            }
            self.priority_changed(index, old);
            next = owner;
        }
    }

    /// Ends the wait of every thread that waits for a lock of `owner`.
    pub(super) fn release_held_locks(&mut self, owner: Index) {
        assert_eq!(self.threads.at(owner).kernel_waiters, 0);
        while let Some(lock) = self.threads.at(owner).first_held_lock.get() {
            let waiter = self.first_lock_waiter(lock);
            self.remove_waiter_only(owner, waiter);
            self.cancel_wait(waiter, ams_results::svc::INVALID_STATE);
        }
    }

    /// Returns the priority of a thread, with what it inherits.
    #[doc(alias = "GetPriority")]
    pub fn priority(&self, thread: ThreadKey) -> Priority {
        self.threads.at(self.threads.locate(thread)).priority
    }

    #[doc(alias = "GetBasePriority")]
    pub fn base_priority(&self, thread: ThreadKey) -> Priority {
        self.threads.at(self.threads.locate(thread)).base_priority
    }

    /// Returns the thread that has the lock for which `thread` waits.
    #[doc(alias = "GetLockOwner")]
    pub fn lock_owner(&self, thread: ThreadKey) -> Option<ThreadKey> {
        let lock = self.threads.at(self.threads.locate(thread)).waiting_lock;
        Some(self.threads.id(self.locks.at(lock.get()?).owner))
    }
}

impl WaitKey {
    fn for_lock(priority: Priority, sequence: u64) -> Self {
        Self::new(WaitGroup::Lock, 0, priority, sequence)
    }
}
