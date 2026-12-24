// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Which thread runs on which core, and what every other thread waits for.
//!
//! [`Scheduler`] has all state that upstream protects with its global scheduler
//! lock: run states, priorities, the queues, held locks, waiters and timers. The
//! kernel puts one of these behind a lock, so `&mut Scheduler` is the proof that
//! the lock is held.
//!
//! Threads, processes and waitable objects are entries in arenas. They refer to
//! each other by index, so a thread can be in a queue, wait for up to 64 objects
//! and have a timer, all at once and without pointers. The kernel names them by
//! a key, see [`Id`].
//!
//! Nothing here blocks or switches. A method that makes the current thread wait
//! returns [`Waiting::Parked`]. The thread stops when the caller releases the
//! lock, and finds its result in [`ThreadStatus::wait_result`] afterwards.

mod address;
mod control;
mod lock;
#[cfg(test)]
mod tests;
mod timer;
mod wait;
mod yields;

use core::sync::atomic::Ordering::{Relaxed, Release, SeqCst};
use core::sync::atomic::{
    AtomicBool, AtomicI32, AtomicI64, AtomicU8, AtomicU16, AtomicU32, AtomicU64, fence,
};

use ams_results::{Error, Result, svc};
use bitflags::bitflags;

use crate::arena::{Arena, Id, Index, Link, Slot, Table};
use crate::cpu::{CoreId, CoreMask, NUM_CORES, Priority};
use crate::priority_queue::{Members, Placement, PriorityQueue, QueueLink};
use crate::tree::{Node, Nodes, Tree};

pub use address::UserMemory;
pub use control::Progress;
pub use lock::{HeldLock, LightLock};
pub use timer::Timeout;
pub use wait::{MAX_OBJECTS, ParkKey, SyncObject, WaitNodes, Waiting};

use lock::LockKey;
use timer::TimerNodes;
use wait::{Wait, WaitKey, WaiterNodes};

/// The name of a thread in the scheduler.
pub type ThreadKey = Id<ThreadEntry>;

/// The name of a process in the scheduler.
pub type ProcessKey = Id<ProcessEntry>;

/// The name of an object that threads can wait for.
pub type SyncKey = Id<SyncObject>;

/// What a thread does, apart from being suspended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "ThreadState")]
#[repr(u16)]
pub enum RunState {
    Initialized = 0,
    Waiting = 1,
    Runnable = 2,
    Terminated = 3,
}

bitflags! {
    /// Why a thread is suspended.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    #[doc(alias = "SuspendType")]
    pub struct Suspension: u16 {
        /// The process is paused.
        const PROCESS = 1 << 4;
        /// The thread is paused.
        const THREAD = 1 << 5;
        /// A debugger stopped the thread.
        const DEBUG = 1 << 6;
        const BACKTRACE = 1 << 7;
        /// The kernel is not ready to run the thread.
        const INIT = 1 << 8;
    }

    /// Work that a thread does before it returns to user mode.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    #[doc(alias = "DpcFlag")]
    pub struct Dpc: u8 {
        const TERMINATING = 1 << 0;
        const TERMINATED = 1 << 1;
        const PERFORM_DESTRUCTION = 1 << 2;
    }
}

/// The run state together with the reasons for which a thread is suspended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RawState(u16);

impl RawState {
    /// The only state in which a thread is in the queues.
    const RUNNABLE: Self = Self(RunState::Runnable as u16);

    const fn new(state: RunState, suspension: Suspension) -> Self {
        Self(state as u16 | suspension.bits())
    }

    const fn state(self) -> RunState {
        match self.0 & 0xF {
            0 => RunState::Initialized,
            1 => RunState::Waiting,
            2 => RunState::Runnable,
            _ => RunState::Terminated,
        }
    }

    const fn suspension(self) -> Suspension {
        Suspension::from_bits_truncate(self.0)
    }
}

/// The part of a thread that is readable without the lock.
#[derive(Debug)]
#[repr(C)]
pub struct ThreadStatus {
    dpc: AtomicU8,
    termination_requested: AtomicBool,
    raw_state: AtomicU16,
    is_pinned: AtomicBool,
    /// The core on which the thread is scheduled, or [`NO_CORE`].
    active_core: AtomicU8,
    /// The virtual cores that the process chose for the thread.
    virtual_affinity: AtomicU64,
    current_core: AtomicU32,
    wait_result: AtomicU32,
    synced_index: AtomicI32,
    yield_count: AtomicI64,
}

const NO_CORE: u8 = u8::MAX;

impl ThreadStatus {
    /// The offset of the [`Dpc`] byte, for the code that returns to user mode.
    pub const DPC_OFFSET: usize = core::mem::offset_of!(Self, dpc);

    pub const fn new(core: CoreId) -> Self {
        Self {
            dpc: AtomicU8::new(0),
            termination_requested: AtomicBool::new(false),
            is_pinned: AtomicBool::new(false),
            active_core: AtomicU8::new(core.index() as u8),
            virtual_affinity: AtomicU64::new(0),
            raw_state: AtomicU16::new(RunState::Initialized as u16),
            current_core: AtomicU32::new(core.index() as u32),
            wait_result: AtomicU32::new(ams_results::svc::NO_SYNCHRONIZATION_OBJECT.raw()),
            synced_index: AtomicI32::new(-1),
            yield_count: AtomicI64::new(-1),
        }
    }

    /// Forgets everything about the last thread that used this.
    fn reset(&self, core: CoreId) {
        let Self {
            dpc,
            termination_requested,
            raw_state,
            is_pinned,
            active_core,
            virtual_affinity,
            current_core,
            wait_result,
            synced_index,
            yield_count,
        } = Self::new(core);
        self.dpc.store(dpc.into_inner(), Relaxed);
        self.termination_requested
            .store(termination_requested.into_inner(), Relaxed);
        self.raw_state.store(raw_state.into_inner(), Relaxed);
        self.is_pinned.store(is_pinned.into_inner(), Relaxed);
        self.active_core.store(active_core.into_inner(), Relaxed);
        self.virtual_affinity
            .store(virtual_affinity.into_inner(), Relaxed);
        self.current_core.store(current_core.into_inner(), Relaxed);
        self.wait_result.store(wait_result.into_inner(), Relaxed);
        self.synced_index.store(synced_index.into_inner(), Relaxed);
        self.yield_count.store(yield_count.into_inner(), Relaxed);
    }

    pub fn state(&self) -> RunState {
        RawState(self.raw_state.load(Relaxed)).state()
    }

    pub fn is_termination_requested(&self) -> bool {
        self.termination_requested.load(Relaxed)
            || self.raw_state.load(Relaxed) == RunState::Terminated as u16
    }

    /// Returns whether no other thread of the process may run on the core.
    pub fn is_pinned(&self) -> bool {
        self.is_pinned.load(Relaxed)
    }

    /// Returns the core on which the thread runs or ran last.
    #[doc(alias = "GetCurrentCore")]
    pub fn current_core(&self) -> CoreId {
        CoreId::new(self.current_core.load(Relaxed) as usize).unwrap_or(CoreId::FIRST)
    }

    /// Returns whether the thread is scheduled on a core.
    #[doc(alias = "GetActiveCore")]
    pub fn is_active_on(&self, core: CoreId) -> bool {
        self.active_core.load(Relaxed) == core.index() as u8
    }

    /// Returns the virtual cores that the process chose for the thread.
    #[doc(alias = "GetVirtualAffinityMask")]
    pub fn virtual_affinity(&self) -> u64 {
        self.virtual_affinity.load(Relaxed)
    }

    /// The scheduler of a core calls this before it switches to the thread.
    pub fn set_current_core(&self, core: CoreId) {
        self.current_core.store(core.index() as u32, Relaxed);
    }

    /// Returns how the last wait of the thread ended.
    pub fn wait_result(&self) -> Result {
        Error::check(self.wait_result.load(Relaxed))
    }

    /// Returns which object ended the last wait for several objects.
    pub fn synced_index(&self) -> Option<usize> {
        usize::try_from(self.synced_index.load(Relaxed)).ok()
    }

    pub fn dpc(&self) -> Dpc {
        Dpc::from_bits_truncate(self.dpc.load(Relaxed))
    }

    #[doc(alias = "RegisterDpc")]
    pub fn add_dpc(&self, dpc: Dpc) {
        self.dpc.fetch_or(dpc.bits(), Relaxed);
    }

    #[doc(alias = "ClearDpc")]
    pub fn remove_dpc(&self, dpc: Dpc) {
        self.dpc.fetch_and(!dpc.bits(), Relaxed);
    }
}

/// The part of a process that is readable without the lock.
#[derive(Debug, Default)]
pub struct ProcessStatus {
    scheduled_count: AtomicI64,
}

impl ProcessStatus {
    pub const fn new() -> Self {
        Self {
            scheduled_count: AtomicI64::new(0),
        }
    }

    /// Returns a number that changes whenever the queues change for a thread of
    /// the process.
    pub fn scheduled_count(&self) -> i64 {
        self.scheduled_count.load(Relaxed)
    }
}

/// The part of a core that is readable without the lock.
#[derive(Debug)]
#[doc(alias = "SchedulingState")]
pub struct CoreStatus {
    needs_scheduling: AtomicBool,
    highest_priority_thread: AtomicU32,
    current_thread: AtomicU32,
    previous_thread: AtomicU32,
    idle_count: AtomicU64,
}

impl CoreStatus {
    pub const fn new() -> Self {
        Self {
            needs_scheduling: AtomicBool::new(true),
            highest_priority_thread: AtomicU32::new(0),
            current_thread: AtomicU32::new(0),
            previous_thread: AtomicU32::new(0),
            idle_count: AtomicU64::new(0),
        }
    }

    pub fn needs_scheduling(&self) -> bool {
        self.needs_scheduling.load(Relaxed)
    }

    /// Asks the core to look for a thread again.
    pub fn request_scheduling(&self) {
        // Pairs with the fence in `take_next`.
        self.needs_scheduling.store(true, Release);
    }

    /// Takes the thread that the core should run now, or `None` for the idle
    /// thread.
    ///
    /// The core has to switch to it, and to call this again if
    /// [`CoreStatus::needs_scheduling`] is set after the switch.
    pub fn take_next(&self) -> Option<ThreadKey> {
        self.needs_scheduling.store(false, Relaxed);
        fence(SeqCst);
        ThreadKey::from_raw(self.highest_priority_thread.load(Relaxed))
    }

    /// Returns the thread on the core, which is `None` for the idle thread only
    /// if it was set that way.
    #[doc(alias = "GetSchedulerCurrentThread")]
    pub fn current_thread(&self) -> Option<ThreadKey> {
        ThreadKey::from_raw(self.current_thread.load(SeqCst))
    }

    /// Publishes a switch. `previous` is the last thread of a process on this
    /// core, if it can continue here.
    pub fn switch_to(&self, thread: ThreadKey, previous: Option<ThreadKey>) {
        let previous = previous.map_or(0, ThreadKey::to_raw);
        self.previous_thread.store(previous, Relaxed);
        self.current_thread.store(thread.to_raw(), SeqCst);
    }

    #[doc(alias = "GetPreviousThread")]
    pub fn previous_thread(&self) -> Option<ThreadKey> {
        ThreadKey::from_raw(self.previous_thread.load(Relaxed))
    }

    /// Returns how often the core became idle. Only counted in debug mode.
    pub fn idle_count(&self) -> u64 {
        self.idle_count.load(Relaxed)
    }
}

impl Default for CoreStatus {
    fn default() -> Self {
        Self::new()
    }
}

/// How a thread starts.
#[derive(Clone, Copy, Debug)]
pub struct ThreadParameters {
    pub status: &'static ThreadStatus,
    pub process: Option<ProcessKey>,
    pub priority: Priority,
    /// The virtual core, which is also the only one in the affinity mask.
    pub virtual_core: usize,
}

/// The core settings of a thread.
#[derive(Clone, Copy, Debug)]
struct Cores {
    ideal: Option<CoreId>,
    affinity: CoreMask,
}

impl Cores {
    /// Returns where a thread goes that must leave its core.
    fn fallback(self) -> Option<CoreId> {
        self.ideal.or(self.affinity.last())
    }
}

/// A thread as the scheduler sees it.
#[derive(Debug)]
pub struct ThreadEntry {
    status: &'static ThreadStatus,
    process: Option<ProcessKey>,
    /// The thread as an object that others can wait for. It is signaled when the
    /// thread ends.
    object: Index,

    raw_state: RawState,
    suspend_requested: Suspension,
    suspend_allowed: Suspension,

    priority: Priority,
    /// The priority without what the thread inherits from waiters.
    base_priority: Priority,
    base_priority_on_unpin: Priority,

    /// The core on which the thread is scheduled, if any.
    core: Option<CoreId>,
    cores: Cores,
    /// The settings to restore when core migration is enabled again.
    original_cores: Cores,
    migration_disables: u32,
    virtual_ideal_core: i32,
    queue_links: [QueueLink; NUM_CORES],
    last_scheduled_tick: i64,

    wait: Wait,
    cancellable: bool,
    wait_cancelled: bool,
    /// The position among the waiters of a lock or in the tree of waiters.
    wait_key: WaitKey,
    wait_node: Node,
    is_queued: bool,

    timer: Option<timer::Timer>,
    timer_node: Node,

    first_held_lock: Link,
    waiting_lock: Link,
    kernel_waiters: u32,
    lock_key: LockKey,
    /// The value for the lock word when this thread gets the lock.
    lock_value: u32,

    is_pinned: bool,
}

impl ThreadEntry {
    fn is_suspend_requested(&self, kind: Suspension) -> bool {
        self.suspend_requested.intersects(kind)
    }

    fn suspension(&self) -> Suspension {
        self.suspend_requested & self.suspend_allowed
    }

    #[doc(alias = "SetActiveCore")]
    fn set_core(&mut self, core: Option<CoreId>) {
        self.core = core;
        let raw = core.map_or(NO_CORE, |core| core.index() as u8);
        self.status.active_core.store(raw, Relaxed);
    }
}

/// The thread of a process that a core runs, and the counters from when it
/// started.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RunningThread {
    pub thread: Option<ThreadKey>,
    pub idle_count: u64,
    pub switch_count: u64,
}

/// A process as the scheduler sees it.
#[derive(Debug)]
pub struct ProcessEntry {
    status: &'static ProcessStatus,
    object: Index,
    /// The most important priority that the process may use.
    highest_priority: Priority,
    pinned_threads: [Option<Index>; NUM_CORES],
    running_threads: [RunningThread; NUM_CORES],
    /// The thread that handles a user mode exception.
    exception_thread: Option<Index>,
    /// The thread that waits with a time for the debugger.
    wait_object_thread: Option<Index>,
}

#[derive(Debug)]
struct Core {
    timers: Tree,
    /// Set when a new timer became the first one.
    new_deadline: Option<i64>,
    highest: Option<Index>,
    switch_count: u64,
}

/// Memory for the entries.
#[derive(Debug)]
pub struct Storage {
    pub threads: &'static mut [Slot<ThreadEntry>],
    /// As many as threads.
    pub wait_nodes: &'static mut [WaitNodes],
    /// As many as threads, because a thread waits for at most one lock.
    pub locks: &'static mut [Slot<HeldLock>],
    pub processes: &'static mut [Slot<ProcessEntry>],
    /// As many as there can be objects to wait for, including threads and
    /// processes.
    pub objects: &'static mut [Slot<SyncObject>],
}

/// The state behind the scheduler lock.
#[derive(Debug)]
#[doc(alias = "KScheduler")]
pub struct Scheduler {
    threads: Table<ThreadEntry>,
    wait_nodes: &'static mut [WaitNodes],
    locks: Arena<HeldLock>,
    processes: Table<ProcessEntry>,
    objects: Arena<SyncObject>,

    queue: PriorityQueue,
    /// Everything that waits for an address or a [`ParkKey`].
    waiters: Tree,
    cores: [Core; NUM_CORES],
    core_status: &'static [CoreStatus; NUM_CORES],

    /// The thread that holds the lock.
    current: Option<Index>,
    is_update_needed: bool,
    terminate_cores: CoreMask,
    counts_idle: bool,

    /// Numbers waiters, so that equal ones stay in order.
    sequence: u64,
    random: u64,
}

impl Members for Table<ThreadEntry> {
    fn placement(&self, index: Index) -> Placement {
        let thread = self.at(index);
        Placement {
            priority: thread.priority,
            core: thread.core,
            affinity: thread.cores.affinity,
        }
    }

    fn link(&self, index: Index, core: CoreId) -> QueueLink {
        self.at(index).queue_links[core.index()]
    }

    fn link_mut(&mut self, index: Index, core: CoreId) -> &mut QueueLink {
        &mut self.at_mut(index).queue_links[core.index()]
    }
}

impl Nodes for WaiterNodes<'_> {
    type Key = WaitKey;

    fn key(&self, index: Index) -> WaitKey {
        self.0.at(index).wait_key
    }

    fn node(&self, index: Index) -> &Node {
        &self.0.at(index).wait_node
    }

    fn node_mut(&mut self, index: Index) -> &mut Node {
        &mut self.0.at_mut(index).wait_node
    }
}

impl Nodes for TimerNodes<'_> {
    type Key = timer::Timer;

    fn key(&self, index: Index) -> timer::Timer {
        self.0.at(index).timer.expect("thread has no timer")
    }

    fn node(&self, index: Index) -> &Node {
        &self.0.at(index).timer_node
    }

    fn node_mut(&mut self, index: Index) -> &mut Node {
        &mut self.0.at_mut(index).timer_node
    }
}

impl Scheduler {
    /// Creates a scheduler without threads.
    ///
    /// `seed` should be random. It keeps processes from predicting the shape of
    /// the trees.
    pub fn new(storage: Storage, core_status: &'static [CoreStatus; NUM_CORES], seed: u64) -> Self {
        assert!(storage.wait_nodes.len() >= storage.threads.len());
        assert!(storage.locks.len() >= storage.threads.len());
        Self {
            threads: Table::new(storage.threads),
            wait_nodes: storage.wait_nodes,
            locks: Arena::new(storage.locks),
            processes: Table::new(storage.processes),
            objects: Arena::new(storage.objects),
            queue: PriorityQueue::new(),
            waiters: Tree::new(),
            cores: [const {
                Core {
                    timers: Tree::new(),
                    new_deadline: None,
                    highest: None,
                    switch_count: 0,
                }
            }; NUM_CORES],
            core_status,
            current: None,
            is_update_needed: false,
            terminate_cores: CoreMask::EMPTY,
            counts_idle: false,
            sequence: 0,
            random: seed | 1,
        }
    }

    /// Counts how often cores are idle from now on.
    pub fn enable_idle_count(&mut self) {
        self.counts_idle = true;
    }

    /// Names the thread that has the lock. The lock calls this.
    pub fn set_current(&mut self, thread: Option<ThreadKey>) {
        debug_assert!(thread.is_none_or(|thread| self.threads.get(thread).is_some()));
        self.current = thread.map(ThreadKey::position);
    }

    fn current(&self) -> Index {
        self.current.expect("no thread holds the lock")
    }

    /// Returns the thread that has the lock.
    pub fn current_thread(&self) -> ThreadKey {
        self.threads.id(self.current())
    }

    fn next_sequence(&mut self) -> u64 {
        self.sequence += 1;
        self.sequence
    }

    /// Returns a random weight for a tree node (xorshift64*).
    fn weight(&mut self) -> u32 {
        self.random ^= self.random >> 12;
        self.random ^= self.random << 25;
        self.random ^= self.random >> 27;
        (self.random.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 32) as u32
    }

    /// Adds a thread in the slot `index`. Returns `None` if there are too many
    /// objects.
    ///
    /// The thread does not run before [`Scheduler::start_thread`].
    pub fn add_thread(&mut self, index: usize, parameters: ThreadParameters) -> Option<ThreadKey> {
        let core = CoreId::from_virtual(parameters.virtual_core)
            .expect("a thread needs a core that exists");
        let cores = Cores {
            ideal: Some(core),
            affinity: CoreMask::only(core),
        };
        let object = self.objects.insert(SyncObject::new())?;
        let status = parameters.status;
        status.reset(core);
        status
            .virtual_affinity
            .store(1 << parameters.virtual_core, Relaxed);
        let key = self.threads.insert(
            index,
            ThreadEntry {
                status,
                process: parameters.process,
                object,
                raw_state: RawState::new(RunState::Initialized, Suspension::empty()),
                suspend_requested: Suspension::empty(),
                suspend_allowed: Suspension::all(),
                priority: parameters.priority,
                base_priority: parameters.priority,
                base_priority_on_unpin: parameters.priority,
                core: Some(core),
                cores,
                original_cores: cores,
                migration_disables: 0,
                virtual_ideal_core: parameters.virtual_core as i32,
                queue_links: [QueueLink::UNLINKED; NUM_CORES],
                last_scheduled_tick: 0,
                wait: Wait::None,
                cancellable: false,
                wait_cancelled: false,
                wait_key: WaitKey::NONE,
                wait_node: Node::UNLINKED,
                is_queued: false,
                timer: None,
                timer_node: Node::UNLINKED,
                first_held_lock: Link::NONE,
                waiting_lock: Link::NONE,
                kernel_waiters: 0,
                lock_key: LockKey::User(0),
                lock_value: 0,
                is_pinned: false,
            },
        );
        Some(key)
    }

    /// Adds the thread that already runs on a core, or its idle thread.
    pub fn add_running_thread(
        &mut self,
        index: usize,
        parameters: ThreadParameters,
    ) -> Option<ThreadKey> {
        let key = self.add_thread(index, parameters)?;
        self.set_raw_state(key.position(), RawState::RUNNABLE);
        Some(key)
    }

    /// Removes a thread that has ended or never started. Everything that still
    /// waits for one of its locks gets an error.
    #[doc(alias = "Finalize")]
    pub fn remove_thread(&mut self, thread: ThreadKey) {
        let index = self.threads.locate(thread);
        self.release_held_locks(index);
        self.clear_previous_thread(thread);
        let entry = self.threads.remove(thread);
        assert!(
            matches!(
                entry.raw_state.state(),
                RunState::Initialized | RunState::Terminated
            ),
            "removed a thread that can run"
        );
        self.objects.remove(entry.object);
    }

    /// Adds a process in the slot `index`. Returns `None` if there are too many
    /// objects.
    pub fn add_process(
        &mut self,
        index: usize,
        status: &'static ProcessStatus,
        highest_priority: Priority,
    ) -> Option<ProcessKey> {
        let object = self.objects.insert(SyncObject::new())?;
        status.scheduled_count.store(0, Relaxed);
        Some(self.processes.insert(
            index,
            ProcessEntry {
                status,
                object,
                highest_priority,
                pinned_threads: [None; NUM_CORES],
                running_threads: [RunningThread::default(); NUM_CORES],
                exception_thread: None,
                wait_object_thread: None,
            },
        ))
    }

    /// Removes a process without threads.
    pub fn remove_process(&mut self, process: ProcessKey) {
        let entry = self.processes.remove(process);
        self.objects.remove(entry.object);
    }

    /// Returns the object that is signaled when the thread ends.
    pub fn thread_object(&self, thread: ThreadKey) -> SyncKey {
        let index = self.threads.locate(thread);
        self.objects.id(self.threads.at(index).object)
    }

    /// Returns the object that is signaled when the process changes its state.
    pub fn process_object(&self, process: ProcessKey) -> SyncKey {
        let index = self.processes.locate(process);
        self.objects.id(self.processes.at(index).object)
    }

    /// Returns what the cores run for a process. Only known in debug mode.
    #[doc(alias = "GetRunningThread")]
    pub fn running_threads(&self, process: ProcessKey) -> [RunningThread; NUM_CORES] {
        self.processes
            .at(self.processes.locate(process))
            .running_threads
    }

    /// Returns the thread of a process that a core runs, or the last one before the
    /// core became idle. Only known in debug mode.
    pub fn active_thread(&self, process: ProcessKey, core: CoreId) -> Result<ThreadKey> {
        let running = self.running_threads(process)[core.index()];
        if running.idle_count != self.core_status[core.index()].idle_count() {
            return Err(svc::NO_THREAD);
        }
        running
            .thread
            .filter(|&key| self.is_on_core(key, core))
            .ok_or(svc::UNKNOWN_THREAD)
    }

    /// Returns the thread that `core` ran right before the current one, if it
    /// belongs to the process. The current thread must run on that core. The
    /// result does not run before the lock is released. Only known in debug mode.
    pub fn interrupted_thread(&self, process: ProcessKey, core: CoreId) -> Result<ThreadKey> {
        let running = self.running_threads(process)[core.index()];
        let switch_count = self.cores[core.index()].switch_count;
        if let Some(key) = running.thread
            && running.switch_count + 1 == switch_count
            && self.is_on_core(key, core)
            && self.core_running(key.position()).is_none()
        {
            return Ok(key);
        }
        Err(
            if self.core_status[core.index()].idle_count() + 1 == switch_count {
                svc::NO_THREAD
            } else {
                svc::UNKNOWN_THREAD
            },
        )
    }

    /// Returns the last thread of a process that `core` ran before the current one,
    /// which must run on that core. This is the current thread if the core was only
    /// idle in between. Any other result does not run before the lock is released.
    pub fn last_thread(&self, process: ProcessKey, core: CoreId) -> Result<ThreadKey> {
        let last = self.core_status[core.index()].previous_thread();
        let last = last.and_then(|key| Some((key, self.threads.get(key)?)));
        let (key, entry) = last.ok_or(svc::NO_THREAD)?;
        if entry.process != Some(process) {
            return Err(svc::UNKNOWN_THREAD);
        }
        match self.core_running(key.position()) {
            Some(other) if other != core => Err(svc::NO_THREAD),
            _ => Ok(key),
        }
    }

    /// Returns whether a thread still exists and is meant for a core.
    fn is_on_core(&self, thread: ThreadKey, core: CoreId) -> bool {
        let entry = self.threads.get(thread);
        entry.is_some_and(|entry| entry.core == Some(core))
    }

    fn process_of(&mut self, thread: Index) -> Option<&mut ProcessEntry> {
        let process = self.threads.at(thread).process?;
        self.processes.get_mut(process)
    }

    #[doc(alias = "IncrementScheduledCount")]
    fn note_change(&self, thread: Index) {
        let process = self.threads.at(thread).process;
        if let Some(process) = process.and_then(|process| self.processes.get(process)) {
            process.status.scheduled_count.fetch_add(1, Relaxed);
        }
    }

    fn set_raw_state(&mut self, index: Index, new: RawState) {
        let thread = self.threads.at_mut(index);
        let old = core::mem::replace(&mut thread.raw_state, new);
        thread.status.raw_state.store(new.0, Relaxed);
        if old == new {
            return;
        }
        if old == RawState::RUNNABLE {
            let placement = self.threads.placement(index);
            self.queue.remove(&mut self.threads, index, placement);
        } else if new == RawState::RUNNABLE {
            self.queue.push_back(&mut self.threads, index);
        } else {
            return;
        }
        self.note_change(index);
        self.is_update_needed = true;
    }

    fn set_state(&mut self, index: Index, state: RunState) {
        let suspension = self.threads.at(index).raw_state.suspension();
        self.set_raw_state(index, RawState::new(state, suspension));
    }

    fn is_runnable(&self, index: Index) -> bool {
        self.threads.at(index).raw_state == RawState::RUNNABLE
    }

    #[doc(alias = "OnThreadPriorityChanged")]
    fn priority_changed(&mut self, index: Index, old: Priority) {
        if self.is_runnable(index) {
            let is_running = self.current == Some(index);
            self.queue
                .change_priority(&mut self.threads, index, old, is_running);
            self.note_change(index);
            self.is_update_needed = true;
        }
    }

    #[doc(alias = "OnThreadAffinityMaskChanged")]
    fn affinity_changed(&mut self, index: Index, old: CoreMask, old_core: Option<CoreId>) {
        if self.is_runnable(index) {
            self.queue
                .change_affinity(&mut self.threads, index, old, old_core);
            self.note_change(index);
            self.is_update_needed = true;
        }
    }

    /// Makes a queued thread move to a core.
    fn migrate(&mut self, index: Index, core: Option<CoreId>, to_front: bool) {
        let thread = self.threads.at_mut(index);
        let old = thread.core;
        thread.set_core(core);
        self.queue
            .change_core(&mut self.threads, index, old, to_front);
    }

    fn set_highest(
        &mut self,
        core: CoreId,
        highest: Option<Index>,
        now: &impl Fn() -> i64,
    ) -> CoreMask {
        let state = &mut self.cores[core.index()];
        let previous = core::mem::replace(&mut state.highest, highest);
        if previous == highest {
            return CoreMask::EMPTY;
        }
        if let Some(previous) = previous {
            self.note_change(previous);
            self.threads.at_mut(previous).last_scheduled_tick = now();
        }

        let status = &self.core_status[core.index()];
        if self.counts_idle {
            match highest {
                Some(thread) => {
                    if let Some(process) = self.threads.at(thread).process {
                        let state = &mut self.cores[core.index()];
                        state.switch_count += 1;
                        let running = RunningThread {
                            thread: Some(self.threads.id(thread)),
                            idle_count: status.idle_count(),
                            switch_count: state.switch_count,
                        };
                        if let Some(process) = self.processes.get_mut(process) {
                            process.running_threads[core.index()] = running;
                        }
                    }
                }
                None => {
                    let state = &mut self.cores[core.index()];
                    state.switch_count += 1;
                    status.idle_count.store(state.switch_count, Relaxed);
                }
            }
        }

        let raw = highest.map_or(0, |thread| self.threads.id(thread).to_raw());
        status.highest_priority_thread.store(raw, Relaxed);
        status.request_scheduling();
        CoreMask::only(core)
    }

    /// Returns the thread that a core should run, if threads do not move.
    fn choose_top(&self, core: CoreId, front: Index) -> Option<Index> {
        let thread = self.threads.at(front);
        let Some(process) = thread
            .process
            .and_then(|process| self.processes.get(process))
        else {
            return Some(front);
        };
        match process.pinned_threads[core.index()] {
            // While a thread is pinned, others of its process only run on this
            // core if the kernel needs them.
            Some(pinned)
                if pinned != front
                    && thread.kernel_waiters == 0
                    && process.exception_thread != Some(front) =>
            {
                Some(pinned).filter(|&pinned| self.is_runnable(pinned))
            }
            _ => Some(front),
        }
    }

    /// Finds the best thread for every core. Returns the cores that have to
    /// switch. The lock calls this before it is released.
    #[doc(alias = "UpdateHighestPriorityThreads")]
    pub fn update(&mut self, now: impl Fn() -> i64) -> CoreMask {
        if !core::mem::take(&mut self.is_update_needed) {
            return CoreMask::EMPTY;
        }
        self.choose_threads(now)
    }

    // Most locks change nothing. Inside of `update`, this would cost them the time
    // to save all registers.
    #[inline(never)]
    fn choose_threads(&mut self, now: impl Fn() -> i64) -> CoreMask {
        let mut changed = CoreMask::EMPTY;
        let mut idle = CoreMask::EMPTY;
        let mut top = [None; NUM_CORES];
        for core in CoreId::all() {
            match self.queue.scheduled_front(core) {
                Some(front) => top[core.index()] = self.choose_top(core, front),
                None => idle.insert(core),
            }
            changed = changed | self.set_highest(core, top[core.index()], &now);
        }
        for core in idle.iter() {
            changed = changed | self.fill_idle_core(core, &mut top, &now);
        }
        changed
    }

    /// Moves a thread to a core that has none.
    fn fill_idle_core(
        &mut self,
        core: CoreId,
        top: &mut [Option<Index>; NUM_CORES],
        now: &impl Fn() -> i64,
    ) -> CoreMask {
        // Prefer a thread that waits for another core.
        let mut candidates = [None; NUM_CORES];
        let mut count = 0;
        let mut suggested = self.queue.suggested_front(core);
        while let Some(thread) = suggested {
            let old_core = self.threads.at(thread).core;
            let running = old_core.and_then(|core| top[core.index()]);
            if running != Some(thread) {
                if running.is_some_and(|running| {
                    self.threads.at(running).priority < Priority::HIGHEST_WITH_MIGRATION
                }) {
                    return CoreMask::EMPTY;
                }
                self.migrate(thread, Some(core), false);
                top[core.index()] = Some(thread);
                return self.set_highest(core, Some(thread), now);
            }
            candidates[count] = old_core;
            count += 1;
            suggested = self.queue.suggested_next(&self.threads, core, thread);
        }

        // Otherwise take a running thread, if its core has another one.
        for old_core in candidates.into_iter().flatten() {
            let Some(thread) = top[old_core.index()] else {
                continue;
            };
            if let Some(next) = self.queue.scheduled_next(&self.threads, old_core, thread) {
                top[old_core.index()] = Some(next);
                let changed = self.set_highest(old_core, Some(next), now);
                self.migrate(thread, Some(core), false);
                top[core.index()] = Some(thread);
                return changed | self.set_highest(core, Some(thread), now);
            }
        }
        CoreMask::EMPTY
    }

    /// Takes the cores that must notice that one of their threads has to
    /// terminate.
    pub fn take_terminate_cores(&mut self) -> CoreMask {
        core::mem::take(&mut self.terminate_cores)
    }

    /// Makes every core forget a thread of which it may still have registers.
    #[doc(alias = "ClearPreviousThread")]
    fn clear_previous_thread(&self, thread: ThreadKey) {
        for core in self.core_status {
            // A different value means that the core has moved on.
            let _ = core
                .previous_thread
                .compare_exchange(thread.to_raw(), 0, Relaxed, Relaxed);
        }
    }

    /// Returns the core that runs a thread right now.
    fn core_running(&self, thread: Index) -> Option<CoreId> {
        let key = self.threads.id(thread);
        CoreId::all().find(|core| self.core_status[core.index()].current_thread() == Some(key))
    }
}

impl core::ops::BitOr for CoreMask {
    type Output = Self;

    fn bitor(mut self, other: Self) -> Self {
        other.iter().for_each(|core| self.insert(core));
        self
    }
}
