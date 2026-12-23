// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Threads of the kernel that do work for all others.

use core::sync::atomic::AtomicU32;
use core::sync::atomic::Ordering::Relaxed;

use ams_kern_arch::timer;
use ams_kern_base::cell::{SchedulerCell, Token};
use ams_kern_base::sched;
use ams_kern_base::slab::{self, KRef, Object};
use ams_kern_core::cpu::{CoreId, NUM_CORES, Priority};
use ams_kern_core::scheduler::{ParkKey, Scheduler, Timeout};
use ams_results::Result;
use ams_svc::TICKS_PER_SECOND;

use crate::process::Process;
use crate::thread::Thread;

/// The priority of the threads that end others.
#[doc(alias = "ExitWorkerPriority")]
const EXIT_PRIORITY: i32 = 11;

/// The priority of the thread that lets others take turns.
#[doc(alias = "DpcManagerThreadPriority")]
const ROTATION_PRIORITY: i32 = 3;

/// How long a thread runs before others with the same priority, in ticks. This is
/// ten milliseconds.
#[doc(alias = "DpcManagerTimeout")]
const ROTATION_INTERVAL: i64 = TICKS_PER_SECOND / 100;

/// An object that cannot finish its own end, because the current thread needs it
/// until the last moment.
pub(crate) trait Ending: Object {
    /// Returns the place for the reference that keeps the object while it runs.
    /// Afterwards the [`ExitQueue`] has it, and the place is for the next object
    /// in the queue.
    fn link(&self) -> &SchedulerCell<Option<KRef<Self>>>;

    #[doc(alias = "DoWorkerTaskImpl")]
    fn finish(object: KRef<Self>);
}

/// Objects that wait for a thread to finish their end.
#[doc(alias = "KWorkerTaskManager")]
pub(crate) struct ExitQueue<T: Object> {
    list: SchedulerCell<List<T>>,
}

struct List<T: Object> {
    first: Option<KRef<T>>,
    last: Option<KRef<T>>,
}

pub(crate) static THREADS: ExitQueue<Thread> = ExitQueue::new();
pub(crate) static PROCESSES: ExitQueue<Process> = ExitQueue::new();

impl<T: Ending> ExitQueue<T> {
    const fn new() -> Self {
        Self {
            list: SchedulerCell::new(List {
                first: None,
                last: None,
            }),
        }
    }

    /// Adds an object that runs. Its place must have the reference to itself.
    #[doc(alias = "AddTask")]
    pub(crate) fn push(&'static self, scheduler: &mut Scheduler, token: &mut Token, object: &T) {
        let object = object.link().borrow_mut(token).take();
        let object = object.expect("the object does not run");
        let last = self.list.borrow_mut(token).last.replace(object.clone());
        match last {
            Some(last) => *last.link().borrow_mut(token) = Some(object),
            None => self.list.borrow_mut(token).first = Some(object),
        }
        scheduler.unpark_one(ParkKey::of(self), Ok(()));
    }

    #[doc(alias = "GetTask")]
    fn pop(&self, token: &mut Token) -> Option<KRef<T>> {
        let first = self.list.borrow_mut(token).first.take()?;
        let next = first.link().borrow_mut(token).take();
        let list = self.list.borrow_mut(token);
        if next.is_none() {
            list.last = None;
        }
        list.first = next;
        Some(first)
    }

    #[doc(alias = "ThreadFunction")]
    fn run(&'static self) -> ! {
        loop {
            let next = {
                let mut guard = sched::lock();
                let (scheduler, token) = guard.split();
                let next = self.pop(token);
                if next.is_none() {
                    let _ = scheduler.park(ParkKey::of(self), Timeout::Forever, false);
                }
                next
            };
            if let Some(object) = next {
                T::finish(object);
                slab::destroy_closed();
            }
        }
    }
}

/// The priority whose threads take turns, for each core.
static ROTATED: [AtomicU32; NUM_CORES] = [const { AtomicU32::new(0) }; NUM_CORES];

/// Lets the threads with `priority` take turns on a core.
pub fn set_rotated_priority(core: CoreId, priority: Priority) {
    ROTATED[core.index()].store(priority.value() as u32, Relaxed);
}

#[doc(alias = "DpcManagerPreemptionThreadFunction")]
fn rotate(_: usize) -> ! {
    loop {
        let end = timer::tick() + ROTATION_INTERVAL;
        let _ = sched::lock().sleep(Timeout::At(end));
        let mut scheduler = sched::lock();
        for core in CoreId::all() {
            let priority = ROTATED[core.index()].load(Relaxed) as i32;
            if priority > ROTATION_PRIORITY
                && let Some(priority) = Priority::new(priority)
            {
                scheduler.rotate_queue(core, priority);
            }
        }
    }
}

/// Starts the threads that do work for all others. This is a task for the last
/// core.
#[doc(alias = "Initialize")]
pub fn start(core: CoreId) -> Result {
    let start = |priority: i32, entry| {
        let priority = Priority::new(priority).expect("the priority exists");
        Thread::start_kernel(priority, core.index(), entry, 0)
    };
    start(EXIT_PRIORITY, |_| THREADS.run())?;
    start(EXIT_PRIORITY, |_| PROCESSES.run())?;
    start(ROTATION_PRIORITY, rotate)
}
