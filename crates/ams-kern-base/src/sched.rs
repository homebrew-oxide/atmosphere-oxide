// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The scheduler lock and the switch between threads.
//!
//! A core switches when [`SchedulerGuard`] or [`DispatchGuard`] is dropped, or at
//! the end of an interrupt. The switch happens on a stack of the core, so another
//! core can already continue the old thread while this one looks for the next.
//! The idle threads have no code of their own. A core that runs one stays in the
//! middle of the switch and waits for interrupts there.

use core::cell::UnsafeCell;
use core::fmt;
use core::marker::PhantomData;
use core::ops::{Deref, DerefMut};
use core::ptr;
use core::sync::atomic::Ordering::{Acquire, Relaxed, Release};
use core::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64};

use ams_kern_arch::context::{self, ThreadContext};
use ams_kern_arch::exception::ThreadFlags;
use ams_kern_arch::gic::Ipi;
use ams_kern_arch::{SetOnce, cpu, debug, timer};
use ams_kern_core::address::VirtualAddress;
use ams_kern_core::cpu::{CoreId, NUM_CORES, Priority};
use ams_kern_core::scheduler::{
    CoreStatus, RunState, Scheduler, Storage, ThreadKey, ThreadParameters,
};

use crate::cell::Token;
use crate::interrupt;
use crate::process::KERNEL_TRANSLATION;
use crate::thread::{self, ThreadControl};

/// The part of a core that only the core itself uses.
#[derive(Debug)]
struct Core {
    /// The end of the stack for switches.
    stack: AtomicU64,
    /// When the core switched the last time.
    last_switch: AtomicI64,
    /// For how long the idle thread has worked for interrupts.
    interrupt_time: AtomicI64,
    is_timer_due: AtomicBool,
    has_handlers: AtomicBool,
}

static CORES: [Core; NUM_CORES] = [const {
    Core {
        stack: AtomicU64::new(0),
        last_switch: AtomicI64::new(0),
        interrupt_time: AtomicI64::new(0),
        is_timer_due: AtomicBool::new(false),
        has_handlers: AtomicBool::new(false),
    }
}; NUM_CORES];

static CORE_STATUS: [CoreStatus; NUM_CORES] = [const { CoreStatus::new() }; NUM_CORES];

/// Returns what everyone can read about a core.
pub fn core_status(core: CoreId) -> &'static CoreStatus {
    &CORE_STATUS[core.index()]
}

/// A lock that threads get in the order in which they ask.
#[derive(Debug)]
#[doc(alias = "KAlignedSpinLock")]
pub(crate) struct TicketLock {
    next: AtomicU32,
    serving: AtomicU32,
}

impl TicketLock {
    pub const fn new() -> Self {
        Self {
            next: AtomicU32::new(0),
            serving: AtomicU32::new(0),
        }
    }

    pub fn lock(&self) {
        let ticket = self.next.fetch_add(1, Relaxed);
        while self.serving.load(Acquire) != ticket {
            core::hint::spin_loop();
        }
    }

    /// Only the owner can call this.
    pub fn unlock(&self) {
        let ticket = self.serving.load(Relaxed);
        self.serving.store(ticket.wrapping_add(1), Release);
    }
}

struct SchedulerLock {
    ticket: TicketLock,
    /// The thread that has the lock, or zero.
    owner: AtomicU32,
    scheduler: UnsafeCell<Scheduler>,
}

// SAFETY: Only the owner of the lock accesses the scheduler.
unsafe impl Sync for SchedulerLock {}

static SCHEDULER: SetOnce<SchedulerLock> = SetOnce::new();

/// Access to the scheduler.
///
/// Dropping this applies all changes. If they make the current thread wait, end
/// or lose its core, that happens before the drop returns.
#[doc(alias = "KScopedSchedulerLock")]
#[must_use = "the lock is released when this is dropped"]
pub struct SchedulerGuard {
    lock: &'static SchedulerLock,
    token: Token,
    not_send: PhantomData<*const ()>,
}

/// Takes the scheduler lock. The current thread stays on its core until the guard
/// is dropped.
///
/// # Panics
///
/// Panics if the thread already has the lock, or before [`initialize`].
pub fn lock() -> SchedulerGuard {
    let current = thread::current();
    disable(current);
    let lock = SCHEDULER.get().expect("there is no scheduler yet");
    let key = current.key();
    assert!(
        lock.owner.load(Relaxed) != key.to_raw(),
        "the scheduler lock is not recursive"
    );
    lock.ticket.lock();
    lock.owner.store(key.to_raw(), Relaxed);
    let mut guard = SchedulerGuard {
        lock,
        token: Token::new(),
        not_send: PhantomData,
    };
    guard.set_current(Some(key));
    guard
}

/// Returns whether the current thread has the scheduler lock.
#[doc(alias = "IsSchedulerLockedByCurrentThread")]
pub fn is_locked_by_current_thread() -> bool {
    let key = thread::current().key().to_raw();
    SCHEDULER
        .get()
        .is_some_and(|lock| lock.owner.load(Relaxed) == key)
}

impl SchedulerGuard {
    /// Also gives access to the values in every
    /// [`SchedulerCell`](crate::cell::SchedulerCell).
    pub fn split(&mut self) -> (&mut Scheduler, &mut Token) {
        // SAFETY: As in `deref_mut`.
        let scheduler = unsafe { &mut *self.lock.scheduler.get() };
        (scheduler, &mut self.token)
    }
}

impl Deref for SchedulerGuard {
    type Target = Scheduler;

    fn deref(&self) -> &Scheduler {
        // SAFETY: The current thread has the lock, and this is its only guard.
        unsafe { &*self.lock.scheduler.get() }
    }
}

impl DerefMut for SchedulerGuard {
    fn deref_mut(&mut self) -> &mut Scheduler {
        // SAFETY: As above, and the guard is borrowed mutably.
        unsafe { &mut *self.lock.scheduler.get() }
    }
}

impl fmt::Debug for SchedulerGuard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SchedulerGuard(..)")
    }
}

impl Drop for SchedulerGuard {
    fn drop(&mut self) {
        let is_panicking = cpu::is_panicking();
        let core = cpu::current_core();
        let (deadline, changed, terminating) = if is_panicking {
            Default::default()
        } else {
            (
                self.take_deadline(core),
                self.update(timer::tick),
                self.take_terminate_cores(),
            )
        };
        self.lock.owner.store(0, Relaxed);
        self.lock.ticket.unlock();
        if is_panicking {
            return;
        }

        if let Some(tick) = deadline {
            timer::set_deadline(tick);
        }
        interrupt::send(Ipi::ThreadTerminate, terminating);
        interrupt::send(Ipi::Scheduler, changed.without(core));

        let current = thread::current();
        debug_assert!(
            current.status().state() != RunState::Waiting
                || current.dispatch_disables.load(Relaxed) == 1,
            "a thread sleeps with a lock"
        );
        enable(current);
    }
}

/// Keeps the current thread on its core.
#[derive(Debug)]
#[doc(alias = "KScopedDisableDispatch")]
#[must_use = "the thread can lose its core when this is dropped"]
pub struct DispatchGuard {
    not_send: PhantomData<*const ()>,
}

pub fn disable_dispatch() -> DispatchGuard {
    disable(thread::current());
    DispatchGuard {
        not_send: PhantomData,
    }
}

impl Drop for DispatchGuard {
    fn drop(&mut self) {
        if !cpu::is_panicking() {
            enable(thread::current());
        }
    }
}

/// Only the thread itself changes its counter, so this needs no atomic addition.
fn disable(current: &ThreadControl) {
    let count = current.dispatch_disables.load(Relaxed);
    current.dispatch_disables.store(count + 1, Relaxed);
}

#[doc(alias = "RescheduleCurrentCore")]
fn enable(current: &'static ThreadControl) {
    let count = current.dispatch_disables.load(Relaxed);
    let count = count.checked_sub(1).expect("dispatch is not disabled");
    current.dispatch_disables.store(count, Relaxed);
    if count == 0 && core_status(cpu::current_core()).needs_scheduling() {
        let _interrupts = cpu::disable_interrupts();
        schedule_if_needed(current);
    }
}

/// Interrupts must be disabled.
fn schedule_if_needed(current: &'static ThreadControl) {
    // The thread may have been on another core when the caller checked this.
    if core_status(cpu::current_core()).needs_scheduling() {
        current.dispatch_disables.store(1, Relaxed);
        schedule(current);
        current.dispatch_disables.store(0, Relaxed);
    }
}

/// Switches to another thread if that became necessary in an interrupt. The
/// interrupt handler calls this at its end.
///
/// The thread cannot switch while it keeps itself on the core. Then it does so
/// when it stops that.
#[doc(alias = "ScheduleOnInterrupt")]
pub fn schedule_after_interrupt() {
    let current = thread::current();
    if current.dispatch_disables.load(Relaxed) == 0 {
        schedule_if_needed(current);
    }
}

/// Lets the current core look for a thread again.
#[doc(alias = "RequestScheduleOnInterrupt")]
pub fn request_scheduling() {
    core_status(cpu::current_core()).request_scheduling();
}

/// Handles the interrupt of the timer. The threads whose time is over wake up
/// when the core runs its idle thread, which happens as soon as possible.
pub(crate) fn on_timer_interrupt() {
    timer::clear_deadline();
    let core = &CORES[cpu::current_core().index()];
    core.is_timer_due.store(true, Relaxed);
}

/// Lets the idle thread of the current core run the handlers of interrupts.
pub(crate) fn add_handlers() {
    let core = &CORES[cpu::current_core().index()];
    core.has_handlers.store(true, Relaxed);
}

/// Returns whether interrupts have left something to do.
#[doc(alias = "IsInterruptTaskRunnable")]
fn has_interrupt_tasks(core: CoreId) -> bool {
    let core = &CORES[core.index()];
    core.is_timer_due.load(Relaxed) || core.has_handlers.load(Relaxed)
}

/// Runs what interrupts have left to do. Only idle threads do this.
#[doc(alias = "DoTasks")]
fn run_interrupt_tasks(core: CoreId) {
    let start = timer::tick();
    if CORES[core.index()].is_timer_due.swap(false, Relaxed) {
        let mut scheduler = lock();
        let next = scheduler.expire_timers(core, timer::tick());
        if let Some(tick) = next {
            timer::set_deadline(tick);
        }
    }
    if CORES[core.index()].has_handlers.swap(false, Relaxed) {
        interrupt::run_handlers(core);
    }
    let elapsed = timer::tick() - start;
    CORES[core.index()]
        .interrupt_time
        .fetch_add(elapsed, Relaxed);
}

/// Returns the ticks for which a thread has run until now.
///
/// With a core, this is the time on that core. The kernel does not count that, so
/// it only knows the time since the current thread got the current core.
#[doc(alias = "GetCpuTime")]
#[doc(alias = "GetLastContextSwitchTime")]
pub fn cpu_time(thread: &ThreadControl, on: Option<CoreId>) -> i64 {
    let _interrupts = cpu::disable_interrupts();
    let core = cpu::current_core();
    let total = match on {
        Some(_) => 0,
        None => thread.cpu_time(),
    };
    if !ptr::eq(thread, thread::current()) || on.is_some_and(|on| on != core) {
        return total;
    }
    total + timer::tick() - CORES[core.index()].last_switch.load(Relaxed)
}

/// Returns the ticks for which the current core had nothing to do. Returns `None`
/// if it is not the one in `core`.
pub fn idle_time(core: Option<CoreId>) -> Option<i64> {
    let _interrupts = cpu::disable_interrupts();
    let current = cpu::current_core();
    let interrupt_time = CORES[current.index()].interrupt_time.load(Relaxed);
    core.is_none_or(|core| core == current)
        .then(|| thread::idle_thread(current).cpu_time() - interrupt_time)
}

/// Leaves the current thread, unless it is still the best one.
///
/// Interrupts must be disabled, and the thread must keep itself on the core.
#[doc(alias = "Schedule")]
pub(crate) fn schedule(current: &'static ThreadControl) {
    let is_last = current.status().state() == RunState::Terminated;
    let stack = &CORES[cpu::current_core().index()].stack;
    let stack = VirtualAddress::new(stack.load(Relaxed));
    // SAFETY: The context belongs to the current thread, and `enter_kernel` was
    // given the stack for this. `choose_next` locks what it returns.
    unsafe { context::switch(current.context_pointer(), is_last, stack, choose_next) };
}

/// Finds the next thread for the current core and makes it the current one.
#[doc(alias = "ScheduleImpl")]
extern "C-unwind" fn choose_next() -> *const ThreadContext {
    let core = cpu::current_core();
    let status = core_status(core);
    let idle = thread::idle_thread(core);
    loop {
        let next = status.take_next();
        if has_interrupt_tasks(core) {
            enter(core, idle);
            run_interrupt_tasks(core);
            // Finding a thread again is part of the switch, not of the task.
            status.request_scheduling();
            continue;
        }

        if let Some(next) = next {
            let next = thread::at(next.index());
            if !lock_context(next, status) {
                continue;
            }
            enter(core, next);
            if status.needs_scheduling() {
                // SAFETY: The thread did not run since the context was locked.
                unsafe { next.context().unlock() };
                continue;
            }
            return next.context_pointer();
        }

        enter(core, idle);
        if status.needs_scheduling() {
            continue;
        }
        // SAFETY: Interrupts are only disabled for the switch, which is in a
        // state here in which an interrupt can change everything.
        if let Some(context) = unsafe { cpu::idle(idle.context_pointer()) } {
            idle.context().try_lock();
            return context;
        }
    }
}

/// Waits until the core that ran a thread before has saved its registers. Returns
/// false if the current core should look for a thread again.
fn lock_context(next: &ThreadControl, status: &CoreStatus) -> bool {
    while !next.context().try_lock() {
        if status.needs_scheduling() {
            return false;
        }
        core::hint::spin_loop();
    }
    true
}

/// Makes `next` the current thread of the core.
#[doc(alias = "SwitchThread")]
fn enter(core: CoreId, next: &'static ThreadControl) {
    let previous = thread::current();
    if next.status().current_core() != core {
        next.status().set_current_core(core);
    }
    if ptr::eq(previous, next) {
        return;
    }

    let status = core_status(core);
    let now = timer::tick();
    let elapsed = now - CORES[core.index()].last_switch.swap(now, Relaxed);
    previous.cpu_time.fetch_add(elapsed, Relaxed);
    let old_process = previous.process();
    let kept = match old_process {
        Some(process) => {
            process.cpu_time.fetch_add(elapsed, Relaxed);
            let status = previous.status();
            (!status.is_termination_requested() && status.is_active_on(core))
                .then(|| previous.key())
        }
        None => status.previous_thread(),
    };

    let new_process = next.process();
    if old_process.map(ptr::from_ref) != new_process.map(ptr::from_ref) {
        let (ttbr, id) = match new_process {
            Some(process) => (process.translation().get(), process.id() as u32),
            None => (KERNEL_TRANSLATION.get(), u32::MAX),
        };
        // SAFETY: `Translation::set` got the value with this promise.
        unsafe { cpu::switch_address_space(ttbr, id) };
    }
    let flags = next.context().flags();
    debug::set_single_step(flags.contains(ThreadFlags::HARDWARE_SINGLE_STEP));
    // SAFETY: This is the switch.
    unsafe { thread::set_current(next) };
    status.switch_to(next.key(), kept);

    cpu::set_thread_local_region(next.user_region_address());
    if let Some(region) = next.user_region() {
        region.thread_cpu_time.store(next.cpu_time() - now, Relaxed);
    }
}

/// Lets a new thread lose its core. This is the first thing that one does.
pub fn finish_thread_start() {
    thread::current().dispatch_disables.store(0, Relaxed);
}

/// Waits until no core runs a thread, which must have ended.
pub fn wait_until_stopped(thread: ThreadKey) {
    for status in &CORE_STATUS {
        while status.current_thread() == Some(thread) {
            core::hint::spin_loop();
        }
    }
}

/// Makes the code that calls this the main thread of a core.
///
/// Locks work from here on, but nothing can wait before [`activate`].
///
/// # Safety
///
/// Each core calls this once, first of all. `stack` must be the end of a stack
/// that is used for nothing else.
pub unsafe fn enter_kernel(core: CoreId, stack: VirtualAddress) {
    CORES[core.index()].stack.store(stack.get(), Relaxed);
    let main = thread::main_thread(core);
    main.initialize_running(boot_key(main_index(core)));
    main.status().set_current_core(core);
    let idle = thread::idle_thread(core);
    idle.initialize_idle(boot_key(idle_index(core)));
    // SAFETY: The caller becomes this thread.
    unsafe { thread::set_current(main) };
}

const fn main_index(core: CoreId) -> usize {
    core.index()
}

const fn idle_index(core: CoreId) -> usize {
    NUM_CORES + core.index()
}

/// Returns the key that the scheduler will give to a boot thread.
fn boot_key(index: usize) -> ThreadKey {
    ThreadKey::first(index)
}

/// Creates the scheduler with the main and idle threads of all cores. Only the
/// first core calls this.
///
/// `storage` needs one thread for each entry in the table of [`thread::set_table`]
/// and [`thread::NUM_BOOT_THREADS`] more. `seed` should be random.
pub fn initialize(storage: Storage, seed: u64) {
    let mut scheduler = Scheduler::new(storage, &CORE_STATUS, seed);
    for (index, priority) in CoreId::all()
        .map(|core| (main_index(core), Priority::MAIN))
        .chain(CoreId::all().map(|core| (idle_index(core), Priority::IDLE)))
    {
        let parameters = ThreadParameters {
            status: thread::at(index).status(),
            process: None,
            priority,
            virtual_core: index % NUM_CORES,
        };
        let key = scheduler.add_running_thread(index, parameters);
        assert_eq!(key, Some(boot_key(index)), "the storage is in use");
    }
    SCHEDULER.set(SchedulerLock {
        ticket: TicketLock::new(),
        owner: AtomicU32::new(0),
        scheduler: UnsafeCell::new(scheduler),
    });
}

/// Starts to run threads on the current core. The main thread continues as a
/// normal one.
#[doc(alias = "Activate")]
pub fn activate() {
    let core = cpu::current_core();
    let current = thread::current();
    CORES[core.index()]
        .last_switch
        .store(timer::tick(), Relaxed);
    core_status(core).switch_to(current.key(), None);
    enable(current);
}
