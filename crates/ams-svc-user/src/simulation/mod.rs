// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A kernel for host tests, on which one thread runs at a time.
//!
//! [`run`] turns the calling thread into the main thread of a simulated
//! process. The threads of that process are real threads, but only one of them
//! runs until it blocks, ends, or wakes a thread with a higher priority. The
//! next thread is the one with the highest priority that waits the longest, as
//! on a single core of the console. Time is virtual. It only passes when every
//! thread waits, and then it jumps to the next timeout. So a test always runs
//! the same way and never sleeps.
//!
//! [`run_shuffled`] picks the next thread at random instead, after every call,
//! to find orders that nobody thought of. The same seed gives the same order.
//!
//! When the main thread returns, the process is over and the other threads
//! never run again. When a thread panics, [`run`] panics too. When all threads
//! wait forever, [`run`] panics with a list of what they wait for.
//!
//! Outside of a simulation the calls work as well, for tests that only need a
//! lock now and then. Time is real there, and waiting means polling. Such a
//! test can run at the same time as a simulation and use the same `static`
//! locks, so simulated threads poll as well while a thread outside owns a lock.
//! Signals from outside never reach a simulation.
//!
//! Both ends of a session are in the same process, so a test runs a server and
//! its clients on different threads. The server gets a copy of the buffers in a
//! request, at new addresses, and the copy goes back to the client with the
//! reply. The memory of transfer memory is copied too, when it is mapped and
//! unmapped. Shared memory is really shared.
//!
//! There is only one real process. An [`OtherProcess`] is what a debugger sees
//! of another one.
//!
//! What it leaves out: priority inheritance, more than one core, light sessions,
//! checks of the memory that messages refer to, and the limits on the number of
//! objects.

mod address;
pub(crate) mod calls;
mod debug;
mod host;
mod kernel;
mod memory;
mod message;
mod outside;
mod session;

use core::cell::{OnceCell, RefCell};
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::boxed::Box;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use ams_svc::{Handle, InfoType, ThreadLocalRegion};
use ams_util::{TimeSpan, TinyMt};

pub use debug::{CORE_COUNT, DebugRegisters, OtherMemory, OtherProcess, OtherThread, Program};
use kernel::{Kernel, Object};

use crate::{OwnedHandle, THREAD_HANDLE_WORD};

/// The priority of the main thread, as the kernel counts it.
pub const MAIN_THREAD_PRIORITY: i32 = 44;

/// The ID of the process.
pub const PROCESS_ID: u64 = 0x51;

struct Process {
    kernel: Mutex<Kernel>,
    /// Signaled when another thread should run.
    switched: Condvar,
}

impl Process {
    fn lock(&self) -> MutexGuard<'_, Kernel> {
        self.kernel.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[repr(align(0x200))]
struct Region(ThreadLocalRegion);

std::thread_local! {
    static PROCESS: RefCell<Option<Arc<Process>>> = const { RefCell::new(None) };
    static REGION: OnceCell<Box<Region>> = const { OnceCell::new() };
}

fn current_process() -> Option<Arc<Process>> {
    PROCESS.with_borrow(Clone::clone)
}

fn new_region() -> Box<Region> {
    static NEXT_OUTSIDE_HANDLE: AtomicU32 = AtomicU32::new(outside::FIRST_HANDLE);
    // SAFETY: The region only has integers.
    let region: Box<Region> = unsafe { Box::new(core::mem::zeroed()) };
    let handle = NEXT_OUTSIDE_HANDLE.fetch_add(1, Relaxed);
    region.0.user[THREAD_HANDLE_WORD].store(handle, Relaxed);
    region
}

/// Returns the region of the current thread, which is valid until the thread
/// ends.
pub(crate) fn thread_local_region() -> *const ThreadLocalRegion {
    REGION.with(|region| &raw const region.get_or_init(new_region).0)
}

/// Makes the current host thread the simulated thread with this handle. Returns
/// the handle from before.
fn enter(process: Option<Arc<Process>>, handle: u32) -> u32 {
    PROCESS.set(process);
    crate::with_thread_local_region(|region| region.user[THREAD_HANDLE_WORD].swap(handle, Relaxed))
}

/// Runs `main` as the main thread of a simulated process.
pub fn run<R>(main: impl FnOnce() -> R) -> R {
    simulate(None, main)
}

/// Like [`run`], with a random order of the threads that depends on `seed`.
pub fn run_shuffled<R>(seed: u32, main: impl FnOnce() -> R) -> R {
    simulate(Some(TinyMt::from_seed(seed)), main)
}

fn simulate<R>(random: Option<TinyMt>, main: impl FnOnce() -> R) -> R {
    // Processes share the statics of the program, so there is only one at a time.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    assert!(current_process().is_none(), "already in a simulation");
    let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);

    let (kernel, main_thread) = Kernel::new(random);
    let process = Arc::new(Process {
        kernel: Mutex::new(kernel),
        switched: Condvar::new(),
    });
    let outside = enter(Some(process.clone()), main_thread);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(main));
    let failure = {
        let mut kernel = process.lock();
        kernel.is_over = true;
        kernel.failure.take()
    };
    enter(None, outside);

    if let Some(failure) = failure {
        std::panic::resume_unwind(failure);
    }
    result.unwrap_or_else(|payload| std::panic::resume_unwind(payload))
}

/// Returns the time since the start of the simulation.
pub fn now() -> TimeSpan {
    let process = current_process().expect("not in a simulation");
    let now = process.lock().now;
    TimeSpan::from_nanos(now)
}

/// Lets time pass while the current thread keeps running.
pub fn advance(time: TimeSpan) {
    let process = current_process().expect("not in a simulation");
    process.lock().advance(time.as_nanos());
    process.preempt();
}

/// Triggers an interrupt that a call to `create_interrupt_event` waits for.
pub fn raise_interrupt(interrupt: i32) {
    let process = current_process().expect("not in a simulation");
    process.lock().raise_interrupt(interrupt);
    process.preempt();
}

/// Returns the number of open handles, to find leaks.
pub fn open_handles() -> usize {
    let process = current_process().expect("not in a simulation");
    process.lock().open_handles()
}

/// Returns whether a thread is blocked in the kernel.
pub fn is_waiting(thread: Handle) -> bool {
    let process = current_process().expect("not in a simulation");
    process.lock().is_waiting(thread)
}

/// Adds a process that a debugger can attach to.
pub fn add_process(process: OtherProcess) {
    let current = current_process().expect("not in a simulation");
    current.lock().add_process(process);
}

/// Changes a process from [`add_process`]. The closure must not make calls to the kernel.
///
/// # Panics
///
/// Panics if there is no process with this ID.
pub fn with_process<R>(id: u64, f: impl FnOnce(&mut OtherProcess) -> R) -> R {
    let process = current_process().expect("not in a simulation");
    let result = process.lock().with_process(id, f);
    process.preempt();
    result
}

/// Returns a handle of a process from [`add_process`].
pub fn process_handle(id: u64) -> OwnedHandle {
    let process = current_process().expect("not in a simulation");
    let handle = process.lock().add_handle(Object::OtherProcess(id));
    // SAFETY: The handle is new.
    unsafe { OwnedHandle::from_raw(Handle(handle)) }
}

/// Sets what `GetInfo` returns for this process and for the kernel.
pub fn set_info(kind: InfoType, sub_kind: u64, value: u64) {
    let process = current_process().expect("not in a simulation");
    process.lock().info.insert((kind, sub_kind), value);
}
