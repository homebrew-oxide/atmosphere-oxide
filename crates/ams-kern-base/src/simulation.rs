// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A kernel with one core for tests on the host.
//!
//! The test itself is the idle thread. It prepares threads, lets them run until
//! all of them wait, and moves the clock.

use std::boxed::Box;
use std::ptr;
use std::sync::{Mutex, MutexGuard, Once};
use std::vec::Vec;

use ams_kern_arch::gic::InterruptId;
use ams_kern_arch::timer;
use ams_kern_core::address::VirtualAddress;
use ams_kern_core::arena::Slot;
use ams_kern_core::cpu::{CoreId, Priority};
use ams_kern_core::scheduler::{
    ProcessKey, Progress, RunState, Storage, ThreadKey, ThreadParameters, WaitNodes,
};

use crate::process::{self, ProcessControl};
use crate::thread::{self, NUM_BOOT_THREADS, Start, ThreadControl};
use crate::{interrupt, sched};

/// The number of threads that [`Simulation::spawn`] can start at once.
const NUM_SPAWNED: usize = 64;
/// The number of threads for objects of other crates. They come first in the
/// table.
pub const NUM_THREADS: usize = 64;
pub const NUM_PROCESSES: usize = 8;

static TURN: Mutex<()> = Mutex::new(());
static START: Once = Once::new();
/// The indices of the threads that do not exist.
static FREE: Mutex<Vec<usize>> = Mutex::new(Vec::new());
static PENDING: Mutex<Option<InterruptId>> = Mutex::new(None);

/// The kernel, for one test at a time. Its state stays for the next test, so a
/// test has to end its threads.
#[derive(Debug)]
pub struct Simulation {
    _turn: MutexGuard<'static, ()>,
}

fn leak<T>(count: usize, make: impl FnMut() -> T) -> &'static mut [T] {
    Vec::leak(std::iter::repeat_with(make).take(count).collect())
}

fn start() {
    let first = NUM_BOOT_THREADS + NUM_THREADS;
    let count = first + NUM_SPAWNED;
    thread::set_table(leak(NUM_THREADS + NUM_SPAWNED, ThreadControl::new));
    process::set_table(leak(NUM_PROCESSES, ProcessControl::new));
    // SAFETY: This is the first call for this core. The host has no use for the
    // stack.
    unsafe { sched::enter_kernel(CoreId::FIRST, VirtualAddress::NULL) };
    let storage = Storage {
        threads: leak(count, || Slot::VACANT),
        wait_nodes: leak(count, || WaitNodes::EMPTY),
        locks: leak(count, || Slot::VACANT),
        processes: leak(NUM_PROCESSES, || Slot::VACANT),
        objects: leak(1024, || Slot::VACANT),
    };
    sched::initialize(storage, 1);
    FREE.lock().unwrap().extend((first..count).rev());
    // The main thread would keep the core busy.
    sched::lock().exit_current_thread();
}

impl Simulation {
    /// Waits for the other tests and makes this thread the idle one.
    ///
    /// # Panics
    ///
    /// Panics if a test before this one failed, because it left the kernel in the
    /// middle of something.
    #[allow(clippy::new_without_default, reason = "this blocks")]
    pub fn new() -> Self {
        let turn = TURN.lock().expect("another test has failed");
        START.call_once(start);
        let idle = thread::idle_thread(CoreId::FIRST);
        idle.context().initialize_running();
        // SAFETY: The last test has ended, and no other thread is running.
        unsafe { thread::set_current(idle) };
        sched::core_status(CoreId::FIRST).switch_to(idle.key(), None);
        Self { _turn: turn }
    }

    /// Runs all threads until they have ended or wait for something.
    pub fn run(&self) {
        sched::request_scheduling();
        sched::schedule(thread::current());
    }

    /// Moves the clock. Every thread runs exactly when its time comes.
    pub fn advance(&self, ticks: i64) {
        let end = timer::tick() + ticks;
        while let Some(deadline) = timer::deadline().filter(|&deadline| deadline <= end) {
            if timer::advance_to(deadline) {
                interrupt::handle(InterruptId::PHYSICAL_TIMER);
            }
            self.run();
        }
        timer::advance_to(end);
    }

    /// Lets an interrupt arrive. Its handler runs with the next call of
    /// [`Simulation::run`].
    pub fn interrupt(&self, id: InterruptId) {
        interrupt::handle(id);
    }

    /// Starts a thread of the kernel. It runs with the next call of
    /// [`Simulation::run`], or at once if a running thread calls this for a more
    /// important one.
    pub fn spawn(&self, priority: i32, run: impl FnOnce() + Send + 'static) -> Thread {
        spawn(priority, None, run)
    }
}

/// Sets the interrupt that [`interrupt::handle_next`] finds.
pub fn set_pending_interrupt(id: InterruptId) {
    *PENDING.lock().unwrap() = Some(id);
}

pub(crate) fn take_pending_interrupt() -> Option<InterruptId> {
    PENDING.lock().unwrap().take()
}

/// Starts a thread, which can belong to a process.
///
/// # Panics
///
/// Panics if there are too many threads or `priority` does not exist.
pub fn spawn(
    priority: i32,
    process: Option<ProcessKey>,
    run: impl FnOnce() + Send + 'static,
) -> Thread {
    let index = FREE.lock().unwrap().pop().expect("there is a free thread");
    let control = thread::at(index);
    let parameters = ThreadParameters {
        status: control.status(),
        process,
        priority: Priority::new(priority).expect("the priority exists"),
        virtual_core: 0,
    };
    let key = sched::lock()
        .add_thread(index, parameters)
        .expect("there is an object left");
    let start = Start {
        id: key.index() as u64,
        stack: VirtualAddress::NULL,
        process,
        user_region: None,
    };
    let run: Box<dyn FnOnce() + Send> = Box::new(run);
    let argument = Box::into_raw(Box::new(run)).expose_provenance();
    // SAFETY: The scheduler has just accepted the thread in this slot, so no other
    // one uses it. It needs no stack here.
    unsafe { control.initialize_kernel(key, &start, enter, argument) };
    let progress = sched::lock().start_thread(key);
    assert!(matches!(progress, Ok(Progress::Done)));
    Thread { key }
}

fn enter(argument: usize) -> ! {
    let run = ptr::with_exposed_provenance_mut::<Box<dyn FnOnce() + Send>>(argument);
    // SAFETY: `spawn` made this pointer for one thread.
    let run = unsafe { Box::from_raw(run) };
    run();
    crate::slab::destroy_closed();
    sched::lock().exit_current_thread();
    unreachable!("an ended thread runs");
}

/// A thread of a [`Simulation`]. Keep this until the thread has ended.
#[derive(Debug)]
pub struct Thread {
    key: ThreadKey,
}

impl Thread {
    pub fn key(&self) -> ThreadKey {
        self.key
    }

    pub fn control(&self) -> &'static ThreadControl {
        thread::at(self.key.index())
    }

    pub fn has_ended(&self) -> bool {
        self.control().status().state() == RunState::Terminated
    }

    /// Returns the current priority, with what the thread inherits.
    pub fn priority(&self) -> i32 {
        sched::lock().priority(self.key).value()
    }
}

/// Makes the slot free for another thread, if this one has ended.
impl Drop for Thread {
    fn drop(&mut self) {
        if self.has_ended() && !std::thread::panicking() {
            sched::lock().remove_thread(self.key);
            FREE.lock().unwrap().push(self.key.index());
        }
    }
}
