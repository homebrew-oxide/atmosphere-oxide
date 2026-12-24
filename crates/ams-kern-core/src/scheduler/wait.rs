// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Threads that wait, and what wakes them.

use core::cmp::Ordering;

use ams_results::{Error, Result, svc};
use ams_svc::ARGUMENT_HANDLE_COUNT_MAX;

use super::{ProcessKey, RawState, RunState, Scheduler, SyncKey, ThreadEntry, ThreadKey, Timeout};
use crate::arena::{Index, Link, Table};
use crate::cpu::Priority;

/// The most objects for which a thread can wait at once.
pub const MAX_OBJECTS: usize = ARGUMENT_HANDLE_COUNT_MAX as usize;

/// Whether the current thread has to wait.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use = "a parked thread has to release the lock and read its result"]
pub enum Waiting {
    /// There is nothing to wait for.
    Done,
    /// The thread stops when the lock is released. The result is in
    /// [`ThreadStatus::wait_result`](super::ThreadStatus::wait_result) when it
    /// continues.
    Parked,
}

/// What a waiting thread waits for. It decides how the wait can end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "KThreadQueue")]
pub(super) enum Wait {
    None,
    Sleep,
    /// For one of the objects in the wait nodes of the thread.
    Objects {
        count: u8,
    },
    /// For a lock of a process.
    UserLock,
    /// For a [`LightLock`](super::LightLock). Nothing but the lock ends this.
    KernelLock,
    /// To handle an exception of a process, after another thread.
    UserException(ProcessKey),
    /// For a condition variable, and after a signal for the lock.
    ConditionVariable,
    /// For a change of the value at an address.
    Address,
    /// For a [`ParkKey`].
    Parked {
        survives_termination: bool,
    },
    /// For [`Scheduler::synchronize_process`].
    Process(ProcessKey),
    /// For a reply or another event that a kernel object tracks.
    Event,
}

/// The kinds of keys in the tree of waiters. Processes only share the last one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum WaitGroup {
    Lock,
    ConditionVariable(ProcessKeyOrder),
    Address(ProcessKeyOrder),
    Process(ProcessKeyOrder),
    Parked,
}

/// The slot of a process, which orders the waiters of different processes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct ProcessKeyOrder(Index);

impl From<ProcessKey> for ProcessKeyOrder {
    fn from(process: ProcessKey) -> Self {
        Self(process.position())
    }
}

/// The order of waiters: the most important thread first, then the one that
/// waits for the longest time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct WaitKey {
    group: WaitGroup,
    address: u64,
    priority: Priority,
    sequence: u64,
}

impl WaitKey {
    pub const NONE: Self = Self {
        group: WaitGroup::Lock,
        address: 0,
        priority: Priority::HIGHEST,
        sequence: 0,
    };

    pub const fn new(group: WaitGroup, address: u64, priority: Priority, sequence: u64) -> Self {
        Self {
            group,
            address,
            priority,
            sequence,
        }
    }

    fn target(&self) -> (WaitGroup, u64) {
        (self.group, self.address)
    }
}

/// The threads as nodes of the tree of waiters or of the waiters of a lock.
pub(super) struct WaiterNodes<'a>(pub &'a mut Table<ThreadEntry>);

/// A name for something in the kernel for which threads wait in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParkKey(u64);

impl ParkKey {
    /// Uses the address of a value as its name.
    pub fn of<T>(value: &T) -> Self {
        Self(core::ptr::from_ref(value).addr() as u64)
    }

    /// The name for waiting until a thread is not pinned anymore. It is never
    /// the address of a value, because it is far too low.
    pub(super) fn unpinned(thread: Index) -> Self {
        Self(thread.get() as u64)
    }
}

/// An optional wait node: a thread and one of its slots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct NodeLink {
    thread: Link,
    slot: u8,
}

impl NodeLink {
    const NONE: Self = Self {
        thread: Link::NONE,
        slot: 0,
    };

    fn new(thread: Index, slot: usize) -> Self {
        Self {
            thread: thread.into(),
            slot: slot as u8,
        }
    }

    fn get(self) -> Option<(Index, usize)> {
        let thread = self.thread.get()?;
        Some((thread, self.slot.into()))
    }
}

/// There are 64 of these for each thread, so their size matters.
#[derive(Clone, Copy, Debug)]
struct WaitNode {
    object: Link,
    prev: NodeLink,
    next: NodeLink,
}

/// The links of one thread to the objects that it waits for.
#[derive(Clone, Debug)]
pub struct WaitNodes([WaitNode; MAX_OBJECTS]);

impl WaitNodes {
    pub const EMPTY: Self = Self(
        [WaitNode {
            object: Link::NONE,
            prev: NodeLink::NONE,
            next: NodeLink::NONE,
        }; MAX_OBJECTS],
    );
}

/// An object that is signaled or not.
#[derive(Debug)]
#[doc(alias = "KSynchronizationObject")]
pub struct SyncObject {
    is_signaled: bool,
    first: NodeLink,
    last: NodeLink,
}

impl SyncObject {
    pub(super) const fn new() -> Self {
        Self {
            is_signaled: false,
            first: NodeLink::NONE,
            last: NodeLink::NONE,
        }
    }
}

impl Scheduler {
    pub(super) fn check_not_terminating(&self, thread: Index) -> Result {
        if self.threads.at(thread).status.is_termination_requested() {
            return Err(svc::TERMINATION_REQUESTED);
        }
        Ok(())
    }

    /// Stops the current thread until something ends the wait.
    pub(super) fn begin_wait(&mut self, wait: Wait, timeout: Timeout) -> Waiting {
        let current = self.current();
        self.threads.at_mut(current).wait = wait;
        self.set_state(current, RunState::Waiting);
        self.set_timer(current, timeout);
        Waiting::Parked
    }

    /// Lets a waiting thread continue.
    fn finish_wait(&mut self, index: Index, result: Result) {
        let thread = self.threads.at_mut(index);
        thread
            .status
            .wait_result
            .store(Error::raw_result(result), super::Relaxed);
        thread.wait = Wait::None;
        thread.cancellable = false;
        self.set_state(index, RunState::Runnable);
        self.cancel_timer(index);
    }

    /// Ends a wait because its reason is gone.
    pub(super) fn end_wait(&mut self, index: Index, result: Result) {
        if self.threads.at(index).raw_state.state() != RunState::Waiting {
            return;
        }
        match self.threads.at(index).wait {
            wait @ (Wait::None | Wait::Sleep | Wait::Objects { .. } | Wait::Process(_)) => {
                panic!("a wait for {wait:?} has no regular end")
            }
            Wait::UserException(process) => {
                let process = self.processes.locate(process);
                self.processes.at_mut(process).exception_thread = Some(index);
            }
            _ => {}
        }
        self.finish_wait(index, result);
    }

    /// Ends a wait early.
    pub(super) fn cancel_wait(&mut self, index: Index, error: Error) {
        let thread = self.threads.at(index);
        if thread.raw_state.state() != RunState::Waiting {
            return;
        }
        match thread.wait {
            Wait::None => panic!("a waiting thread waits for nothing"),
            Wait::KernelLock => return,
            Wait::Parked {
                survives_termination: true,
            } if error == svc::TERMINATION_REQUESTED => return,
            Wait::Objects { count } => self.unlink_nodes(index, count),
            Wait::Process(process) => self.cancel_wait_object(process, index, error),
            Wait::Sleep
            | Wait::UserLock
            | Wait::UserException(_)
            | Wait::ConditionVariable
            | Wait::Address
            | Wait::Parked { .. }
            | Wait::Event => {}
        }
        if let Some(lock) = self.threads.at(index).waiting_lock.get() {
            self.remove_waiter(self.locks.at(lock).owner(), index);
        }
        self.dequeue(index);
        self.finish_wait(index, Err(error));
    }

    /// Lets a thread continue that waits for an event.
    pub fn end_event_wait(&mut self, thread: ThreadKey, result: Result) {
        let index = self.threads.locate(thread);
        if self.threads.at(index).wait == Wait::Event {
            self.end_wait(index, result);
        }
    }

    /// Makes the current thread wait until [`Scheduler::end_event_wait`].
    pub fn wait_event(&mut self, timeout: Timeout) -> Waiting {
        self.begin_wait(Wait::Event, timeout)
    }

    /// Makes the current thread sleep.
    #[doc(alias = "Sleep")]
    pub fn sleep(&mut self, timeout: Timeout) -> Waiting {
        let is_ending = self.check_not_terminating(self.current()).is_err();
        if is_ending || timeout == Timeout::Poll {
            return Waiting::Done;
        }
        self.begin_wait(Wait::Sleep, timeout)
    }

    /// Cancels the wait of a thread for objects, or the next one if the thread
    /// does not wait.
    #[doc(alias = "WaitCancel")]
    pub fn cancel_synchronization(&mut self, thread: ThreadKey) {
        let index = self.threads.locate(thread);
        let entry = self.threads.at_mut(index);
        if entry.raw_state.state() == RunState::Waiting && entry.cancellable {
            entry.wait_cancelled = false;
            self.cancel_wait(index, svc::CANCELLED);
        } else {
            entry.wait_cancelled = true;
        }
    }

    // Keyed waiters.

    /// Adds a thread to the tree of waiters.
    pub(super) fn enqueue(&mut self, index: Index, group: WaitGroup, address: u64) {
        let priority = match group {
            // These are first come, first served.
            WaitGroup::Parked | WaitGroup::Process(_) => Priority::HIGHEST,
            _ => self.threads.at(index).priority,
        };
        let key = WaitKey::new(group, address, priority, self.next_sequence());
        let weight = self.weight();
        let thread = self.threads.at_mut(index);
        assert!(!thread.is_queued && thread.waiting_lock.get().is_none());
        thread.wait_key = key;
        thread.is_queued = true;
        self.waiters
            .insert(&mut WaiterNodes(&mut self.threads), index, weight);
    }

    pub(super) fn dequeue(&mut self, index: Index) {
        if core::mem::take(&mut self.threads.at_mut(index).is_queued) {
            self.waiters
                .remove(&mut WaiterNodes(&mut self.threads), index);
        }
    }

    /// Sorts a waiting thread again after its priority changed.
    // This is at the end of the deepest calls, where a function more costs too much
    // of the stack.
    #[inline(always)]
    pub(super) fn requeue(&mut self, index: Index, priority: Priority) {
        let thread = self.threads.at(index);
        let group = thread.wait_key.group;
        if thread.is_queued && matches!(group, WaitGroup::Parked | WaitGroup::Process(_)) {
            self.threads.at_mut(index).priority = priority;
        } else if thread.is_queued {
            let address = thread.wait_key.address;
            self.dequeue(index);
            self.threads.at_mut(index).priority = priority;
            self.enqueue(index, group, address);
        } else {
            self.threads.at_mut(index).priority = priority;
        }
    }

    /// Returns the first thread that waits for an address.
    pub(super) fn first_waiter(&mut self, group: WaitGroup, address: u64) -> Option<Index> {
        let target = (group, address);
        let nodes = WaiterNodes(&mut self.threads);
        let index = self
            .waiters
            .lower_bound(&nodes, |key| key.target().cmp(&target) == Ordering::Less)?;
        Some(index).filter(|&index| self.threads.at(index).wait_key.target() == target)
    }

    /// Returns the thread that waits for the same address after `index`.
    pub(super) fn next_waiter(&mut self, index: Index) -> Option<Index> {
        let key = self.threads.at(index).wait_key;
        let nodes = WaiterNodes(&mut self.threads);
        let next = self.waiters.lower_bound(&nodes, |other| *other <= key)?;
        Some(next).filter(|&next| self.threads.at(next).wait_key.target() == key.target())
    }

    /// Makes the current thread wait for `key`.
    ///
    /// With `survives_termination`, a request to terminate does not end the
    /// wait. Otherwise it does, and this returns an error if there already was
    /// one.
    pub fn park(
        &mut self,
        key: ParkKey,
        timeout: Timeout,
        survives_termination: bool,
    ) -> Result<Waiting> {
        let current = self.current();
        if !survives_termination {
            self.check_not_terminating(current)?;
        }
        self.enqueue(current, WaitGroup::Parked, key.0);
        let wait = Wait::Parked {
            survives_termination,
        };
        Ok(self.begin_wait(wait, timeout))
    }

    /// Like [`Scheduler::park`], but [`Scheduler::cancel_synchronization`] also
    /// ends the wait.
    pub fn park_cancellable(&mut self, key: ParkKey, timeout: Timeout) -> Result<Waiting> {
        let current = self.current();
        self.check_not_terminating(current)?;
        if core::mem::take(&mut self.threads.at_mut(current).wait_cancelled) {
            return Err(svc::CANCELLED);
        }
        let waiting = self.park(key, timeout, false)?;
        self.threads.at_mut(current).cancellable = true;
        Ok(waiting)
    }

    /// Lets the thread continue that waits for `key` for the longest time.
    pub fn unpark_one(&mut self, key: ParkKey, result: Result) -> Option<ThreadKey> {
        let index = self.first_waiter(WaitGroup::Parked, key.0)?;
        self.dequeue(index);
        self.end_wait(index, result);
        Some(self.threads.id(index))
    }

    /// Lets every thread continue that waits for `key`.
    #[doc(alias = "Broadcast")]
    pub fn unpark_all(&mut self, key: ParkKey, result: Result) {
        while self.unpark_one(key, result).is_some() {}
    }

    /// Returns the thread that waits for `key` for the longest time.
    pub fn first_parked(&mut self, key: ParkKey) -> Option<ThreadKey> {
        let index = self.first_waiter(WaitGroup::Parked, key.0)?;
        Some(self.threads.id(index))
    }

    /// Returns whether a thread waits for `key`.
    pub fn has_parked(&mut self, key: ParkKey) -> bool {
        self.first_parked(key).is_some()
    }

    // Objects.

    /// Adds an object that is not signaled. Returns `None` if there are too
    /// many.
    pub fn create_object(&mut self) -> Option<SyncKey> {
        let index = self.objects.insert(SyncObject::new())?;
        Some(self.objects.id(index))
    }

    /// Removes an object.
    ///
    /// # Panics
    ///
    /// Panics if a thread still waits for it.
    pub fn remove_object(&mut self, object: SyncKey) {
        let index = self.objects.locate(object);
        let object = self.objects.remove(index);
        assert_eq!(object.first, NodeLink::NONE, "an object has waiters");
    }

    #[doc(alias = "IsSignaled")]
    pub fn is_signaled(&self, object: SyncKey) -> bool {
        self.objects.at(self.objects.locate(object)).is_signaled
    }

    /// Changes whether an object is signaled. If it is, all threads that wait
    /// for it continue.
    #[doc(alias = "NotifyAvailable")]
    pub fn set_signaled(&mut self, object: SyncKey, is_signaled: bool) {
        let index = self.objects.locate(object);
        self.objects.at_mut(index).is_signaled = is_signaled;
        if is_signaled {
            self.wake_object(index, Ok(()));
        }
    }

    /// Signals an object whose other end is gone. The threads that already wait
    /// for it get an error, together with the index of the object.
    pub fn signal_closed(&mut self, object: SyncKey, error: Error) {
        let index = self.objects.locate(object);
        self.objects.at_mut(index).is_signaled = true;
        self.wake_object(index, Err(error));
    }

    pub(super) fn wake_object(&mut self, object: Index, result: Result) {
        while let Some((thread, _)) = self.objects.at(object).first.get() {
            let Wait::Objects { count } = self.threads.at(thread).wait else {
                panic!("a linked thread does not wait for objects");
            };
            let synced = self.wait_nodes[thread.get()].0[..usize::from(count)]
                .iter()
                .position(|node| node.object == object.into());
            self.unlink_nodes(thread, count);
            let status = self.threads.at(thread).status;
            let synced = synced.map_or(-1, |index| index as i32);
            status.synced_index.store(synced, super::Relaxed);
            self.finish_wait(thread, result);
        }
    }

    /// Makes the current thread wait until one of the objects is signaled.
    ///
    /// Returns the index of one that already is, or `None` if the thread is
    /// parked. Then the index is in
    /// [`ThreadStatus::synced_index`](super::ThreadStatus::synced_index)
    /// afterwards.
    #[doc(alias = "KSynchronizationObject::Wait")]
    pub fn wait_objects(
        &mut self,
        objects: impl ExactSizeIterator<Item = SyncKey> + Clone,
        timeout: Timeout,
    ) -> Result<Option<usize>> {
        assert!(objects.len() <= MAX_OBJECTS);
        let count = objects.len() as u8;
        let current = self.current();
        self.check_not_terminating(current)?;
        if let Some(index) = objects.clone().position(|object| self.is_signaled(object)) {
            return Ok(Some(index));
        }
        if timeout == Timeout::Poll {
            return Err(svc::TIMED_OUT);
        }
        let thread = self.threads.at_mut(current);
        if core::mem::take(&mut thread.wait_cancelled) {
            return Err(svc::CANCELLED);
        }
        thread.cancellable = true;
        thread.status.synced_index.store(-1, super::Relaxed);

        for (slot, object) in objects.enumerate() {
            let object = self.objects.locate(object);
            let link = NodeLink::new(current, slot);
            let entry = self.objects.at_mut(object);
            let prev = core::mem::replace(&mut entry.last, link);
            match prev.get() {
                Some((thread, slot)) => {
                    self.wait_nodes[thread.get()].0[slot].next = link;
                }
                None => entry.first = link,
            }
            self.wait_nodes[current.get()].0[slot] = WaitNode {
                object: object.into(),
                prev,
                next: NodeLink::NONE,
            };
        }
        let _ = self.begin_wait(Wait::Objects { count }, timeout);
        Ok(None)
    }

    pub(super) fn waits_for(&self, thread: Index, count: u8, object: Index) -> bool {
        self.wait_nodes[thread.get()].0[..usize::from(count)]
            .iter()
            .any(|node| node.object == object.into())
    }

    fn unlink_nodes(&mut self, thread: Index, count: u8) {
        for slot in 0..usize::from(count) {
            let node = &mut self.wait_nodes[thread.get()].0[slot];
            let WaitNode { object, prev, next } = *node;
            let object = object.get().expect("a wait node has no object");
            node.object = Link::NONE;
            match prev.get() {
                Some((thread, slot)) => {
                    self.wait_nodes[thread.get()].0[slot].next = next;
                }
                None => self.objects.at_mut(object).first = next,
            }
            match next.get() {
                Some((thread, slot)) => {
                    self.wait_nodes[thread.get()].0[slot].prev = prev;
                }
                None => self.objects.at_mut(object).last = prev,
            }
        }
    }

    // Waiting together with the other threads of a process.

    /// Makes the current thread wait together with others of a process.
    ///
    /// One thread can wait with a time. When it is over, or when a thread calls
    /// this with [`Timeout::Poll`], the wait ends for all of them.
    #[doc(alias = "KWaitObject::Synchronize")]
    pub fn synchronize_process(
        &mut self,
        process: ProcessKey,
        timeout: Timeout,
    ) -> Result<Waiting> {
        let current = self.current();
        self.check_not_terminating(current)?;
        let slot = self.processes.locate(process);
        if timeout != Timeout::Forever && self.processes.at(slot).wait_object_thread.is_some() {
            return Err(svc::BUSY);
        }
        let group = WaitGroup::Process(process.into());
        if timeout == Timeout::Poll {
            self.time_out_group(group);
            return Ok(Waiting::Done);
        }
        if timeout != Timeout::Forever {
            self.processes.at_mut(slot).wait_object_thread = Some(current);
        }
        self.enqueue(current, group, 0);
        Ok(self.begin_wait(Wait::Process(process), timeout))
    }

    fn time_out_group(&mut self, group: WaitGroup) {
        while let Some(index) = self.first_waiter(group, 0) {
            self.dequeue(index);
            self.finish_wait(index, Err(svc::TIMED_OUT));
        }
    }

    fn cancel_wait_object(&mut self, process: ProcessKey, index: Index, error: Error) {
        self.dequeue(index);
        let slot = self.processes.locate(process);
        if self.processes.at(slot).wait_object_thread == Some(index) {
            self.processes.at_mut(slot).wait_object_thread = None;
            if error == svc::TIMED_OUT {
                self.time_out_group(WaitGroup::Process(process.into()));
            }
        }
    }

    /// Returns whether a thread is suspended or will be when it stops waiting.
    pub fn is_suspended(&self, thread: ThreadKey) -> bool {
        let thread = self.threads.at(self.threads.locate(thread));
        !thread.suspension().is_empty()
    }

    pub(super) fn update_state(&mut self, index: Index) {
        let thread = self.threads.at(index);
        let state = RawState::new(thread.raw_state.state(), thread.suspension());
        self.set_raw_state(index, state);
    }
}
