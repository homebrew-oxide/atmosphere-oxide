// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Threads as objects.
//!
//! What decides when a thread runs is in the
//! [`Scheduler`](ams_kern_core::scheduler::Scheduler), and what a core needs to
//! run it is in its [`ThreadControl`].

use core::sync::atomic::Ordering::Relaxed;
use core::sync::atomic::{AtomicBool, AtomicU64};

use ams_kern_arch::exception::{ExceptionContext, ThreadFlags};
use ams_kern_base::cell::SchedulerCell;
use ams_kern_base::mutex::LightMutex;
use ams_kern_base::resource_limit::Reservation;
use ams_kern_base::slab::{self, KRef, Kind, Object, Slab, UniqueRef};
use ams_kern_base::thread::{self, NUM_BOOT_THREADS, Start, ThreadControl};
use ams_kern_base::{interrupt, sched};
use ams_kern_core::address::ProcessAddress;
use ams_kern_core::cpu::Priority;
use ams_kern_core::resource::Resource;
use ams_kern_core::scheduler::{
    ProcessKey, Progress, RunState, Suspension, SyncKey, ThreadKey, ThreadParameters, Timeout,
};
use ams_results::{Result, svc};
use ams_svc::{ThreadActivity, ThreadLocalRegion};

use crate::exception::{self, permissions};
use crate::memory::KernelStack;
use crate::process::Process;
use crate::worker::{self, Ending};
use crate::{current, debug, kernel, sync};

/// A thread.
#[derive(Debug)]
#[doc(alias = "KThread")]
pub struct Thread {
    /// The names in the scheduler.
    names: Option<(ThreadKey, SyncKey)>,
    process: Option<KRef<Process>>,
    stack: Option<KernelStack>,
    user_region: Option<ProcessAddress>,
    is_listed: AtomicBool,
    reservation: Option<Reservation>,
    /// Held while something changes that a paused thread shows to others.
    #[doc(alias = "m_activity_pause_lock")]
    activity: LightMutex<()>,
    link: SchedulerCell<Option<KRef<Self>>>,
    fault: Fault,
}

/// The exception that a process is handling itself.
#[derive(Debug)]
struct Fault {
    esr: AtomicU64,
    far: AtomicU64,
    instruction: AtomicU64,
}

/// The first identifier after the ones of the threads that start the cores.
static NEXT_ID: AtomicU64 = AtomicU64::new(NUM_BOOT_THREADS as u64);

/// How a thread of a process starts.
#[derive(Clone, Copy, Debug)]
pub struct UserStart {
    pub entry: ProcessAddress,
    /// The first two registers.
    pub arguments: [u64; 2],
    /// The end of the stack.
    pub stack: ProcessAddress,
    pub priority: Priority,
    pub virtual_core: usize,
}

impl Object for Thread {
    const KIND: Kind = Kind::Thread;
    const EMPTY: Self = Self {
        names: None,
        process: None,
        stack: None,
        user_region: None,
        is_listed: AtomicBool::new(false),
        reservation: None,
        activity: LightMutex::new(()),
        link: SchedulerCell::new(None),
        fault: Fault {
            esr: AtomicU64::new(0),
            far: AtomicU64::new(0),
            instruction: AtomicU64::new(0),
        },
    };
    type Leftover = (Option<Reservation>, Option<KRef<Process>>);

    fn slab() -> &'static Slab<Self> {
        static SLAB: Slab<Thread> = Slab::new();
        &SLAB
    }

    fn destroy(&mut self) -> Self::Leftover {
        if let Some(process) = &self.process {
            if let Some((key, _)) = self.names
                && *self.is_listed.get_mut()
            {
                process.remove_thread(key);
            }
            if let Some(address) = self.user_region.take() {
                process.free_thread_local_region(address);
            }
        }
        *self.is_listed.get_mut() = false;
        if let Some((key, _)) = self.names.take() {
            sched::lock().remove_thread(key);
        }
        self.stack = None;
        (self.reservation.take(), self.process.take())
    }
}

impl Thread {
    /// Creates a thread of a process. It counts for the limit of the process.
    #[doc(alias = "InitializeUserThread")]
    pub fn new_user(process: &KRef<Process>, start: &UserStart) -> Result<KRef<Self>> {
        let reservation = Reservation::new(process.resource_limit(), Resource::Threads, 1)
            .ok_or(svc::LIMIT_REACHED)?;
        let mut thread = Self::allocate(reservation)?;
        thread.process = Some(process.clone());
        let (address, region) = process.new_thread_local_region()?;
        thread.user_region = Some(address);

        let key = process.key();
        let (key, start_values) = Self::add(
            &mut thread,
            Some(key),
            start.priority,
            start.virtual_core,
            Some((address, region)),
        );
        let user = ExceptionContext::for_thread(
            start.entry,
            start.stack,
            start.arguments,
            process.is_64_bit(),
            crate::memory::random(),
        );
        let control = thread::at(key.index());
        // SAFETY: The scheduler has just accepted the thread in this slot, and it
        // cannot run yet. The stack and the region belong to the thread, which
        // frees them after its end.
        unsafe { control.initialize_user(key, &start_values, enter_user_thread, &user) };
        control
            .context()
            .set_flag(ThreadFlags::IN_EXCEPTION_HANDLER);
        control.set_allowed_calls(permissions::for_thread(process.allowed_calls()));

        let thread = thread.share();
        process.add_thread(&thread);
        Ok(thread)
    }

    /// Starts a thread of the kernel.
    #[doc(alias = "InitializeKernelThread")]
    pub fn start_kernel(
        priority: Priority,
        virtual_core: usize,
        entry: fn(usize) -> !,
        argument: usize,
    ) -> Result {
        let limit = kernel::system_resource_limit();
        let reservation =
            Reservation::new(limit, Resource::Threads, 1).ok_or(svc::LIMIT_REACHED)?;
        let mut thread = Self::allocate(reservation)?;
        let (key, start) = Self::add(&mut thread, None, priority, virtual_core, None);
        // SAFETY: As in `new_user`.
        unsafe { thread::at(key.index()).initialize_kernel(key, &start, entry, argument) };
        Self::run(&thread.share())
    }

    fn allocate(reservation: Reservation) -> Result<UniqueRef<Self>> {
        let mut thread = Self::slab().allocate().ok_or(svc::OUT_OF_RESOURCE)?;
        thread.reservation = Some(reservation);
        thread.stack = Some(KernelStack::new()?);
        Ok(thread)
    }

    /// Adds the thread to the scheduler.
    fn add(
        thread: &mut UniqueRef<Self>,
        process: Option<ProcessKey>,
        priority: Priority,
        virtual_core: usize,
        user_region: Option<(ProcessAddress, &'static ThreadLocalRegion)>,
    ) -> (ThreadKey, Start) {
        let index = NUM_BOOT_THREADS + thread.index();
        let parameters = ThreadParameters {
            status: thread::at(index).status(),
            process,
            priority,
            virtual_core,
        };
        let mut scheduler = sched::lock();
        let key = scheduler
            .add_thread(index, parameters)
            .expect("the scheduler has an object for each thread");
        thread.names = Some((key, scheduler.thread_object(key)));
        drop(scheduler);
        let stack = thread.stack.as_ref().expect("the thread has a stack");
        let start = Start {
            id: NEXT_ID.fetch_add(1, Relaxed),
            stack: stack.end(),
            process,
            user_region,
        };
        (key, start)
    }

    #[doc(alias = "GetThreadId")]
    pub fn id(&self) -> u64 {
        self.control().id()
    }

    /// Returns the name in the scheduler.
    pub fn key(&self) -> ThreadKey {
        self.names.expect("the thread is not set up").0
    }

    /// Returns the name of the object that is signaled when the thread has ended.
    pub fn object(&self) -> SyncKey {
        self.names.expect("the thread is not set up").1
    }

    pub fn control(&self) -> &'static ThreadControl {
        thread::at(self.key().index())
    }

    /// Returns `None` for a thread of the kernel.
    #[doc(alias = "GetOwnerProcess")]
    pub fn process(&self) -> Option<&KRef<Process>> {
        self.process.as_ref()
    }

    pub fn is_termination_requested(&self) -> bool {
        self.control().status().is_termination_requested()
    }

    /// Finds a thread by its identifier.
    #[doc(alias = "GetThreadFromId")]
    pub fn from_id(id: u64) -> Option<KRef<Self>> {
        Self::slab().iter().find(|thread| thread.id() == id)
    }

    /// Lets a new thread run.
    #[doc(alias = "Run")]
    pub fn run(this: &KRef<Self>) -> Result {
        let key = this.key();
        if this.process.is_some() && !kernel::is_ready() {
            sched::lock().request_suspend(key, Suspension::INIT);
        }
        loop {
            let mut guard = sched::lock();
            let (scheduler, token) = guard.split();
            match scheduler.start_thread(key)? {
                Progress::Retry => continue,
                Progress::Done => {}
            }
            if let Some(process) = &this.process {
                process.count_running_thread();
            }
            *this.link.borrow_mut(token) = Some(this.clone());
            return Ok(());
        }
    }

    /// Ends the current thread.
    #[doc(alias = "Exit")]
    pub fn exit_current() -> ! {
        let this = current::thread();
        if let Some(process) = &this.process {
            debug::report_thread_exit(process);
            if let Some(reservation) = &this.reservation {
                reservation.announce_release();
            }
            process.release_running_thread();
        }
        slab::destroy_closed();

        let mut guard = sched::lock();
        let (scheduler, token) = guard.split();
        scheduler.exit_current_thread();
        worker::THREADS.push(scheduler, token, &this);
        // The queue has another reference.
        drop(this);
        drop(guard);
        unreachable!("an ended thread runs");
    }

    /// Asks the thread to end and waits until it has.
    #[doc(alias = "Terminate")]
    pub fn terminate(&self) -> Result {
        let state = sched::lock().request_terminate(self.key());
        if state != RunState::Terminated {
            sync::wait(&[self.object()], Timeout::Forever)?;
        }
        Ok(())
    }

    /// Pauses the thread or lets it continue. When this returns, a paused thread
    /// does not run anymore.
    #[doc(alias = "SetActivity")]
    pub fn set_activity(&self, activity: ThreadActivity) -> Result {
        let _activity = self.activity.lock();
        let key = self.key();
        sched::lock().set_activity(key, activity)?;
        if activity == ThreadActivity::PAUSED {
            while sched::lock().wait_paused(key)? == Progress::Retry {}
        }
        Ok(())
    }

    /// Changes on which cores the thread runs. When this returns, it does not run
    /// on others anymore.
    #[doc(alias = "SetCoreMask")]
    pub fn set_core_mask(&self, ideal_core: i32, affinity: u64) -> Result {
        let _activity = self.activity.lock();
        let key = self.key();
        let affinity = sched::lock().set_core_mask(key, ideal_core, affinity)?;
        while sched::lock().wait_migrated(key, affinity)? == Progress::Retry {}
        Ok(())
    }

    /// Returns the registers of the process, which must have paused the thread.
    #[doc(alias = "GetThreadContext3")]
    pub fn paused_context(&self) -> Result<ams_svc::aarch64::ThreadContext> {
        let _activity = self.activity.lock();
        let scheduler = sched::lock();
        if !scheduler.is_suspend_requested(self.key(), Suspension::THREAD) {
            return Err(svc::INVALID_STATE);
        }
        if self.is_termination_requested() {
            return Ok(Default::default());
        }
        // SAFETY: The thread is paused, so it does not run while the scheduler is
        // locked. `set_activity` has waited for that with the same lock.
        Ok(unsafe { self.control().paused_context() })
    }

    /// Remembers an exception that the process handles itself.
    #[doc(alias = "SaveDebugParams")]
    pub(crate) fn save_fault(&self, esr: u64, far: u64, instruction: u32) {
        self.fault.esr.store(esr, Relaxed);
        self.fault.far.store(far, Relaxed);
        self.fault
            .instruction
            .store(u64::from(instruction), Relaxed);
    }

    /// Returns the values of [`save_fault`](Self::save_fault).
    #[doc(alias = "RestoreDebugParams")]
    pub(crate) fn saved_fault(&self) -> (u64, u64, u32) {
        (
            self.fault.esr.load(Relaxed),
            self.fault.far.load(Relaxed),
            self.fault.instruction.load(Relaxed) as u32,
        )
    }

    pub(crate) fn set_listed(&self) {
        self.is_listed.store(true, Relaxed);
    }
}

impl Ending for Thread {
    fn link(&self) -> &SchedulerCell<Option<KRef<Self>>> {
        &self.link
    }

    #[doc(alias = "FinishTermination")]
    fn finish(object: KRef<Self>) {
        let key = object.key();
        if let Some(process) = &object.process {
            sched::wait_until_stopped(key);
            interrupt::synchronize_cores(process.physical_core_mask());
        }
        sched::lock().finish_exit(key);
    }
}

/// The first code of a thread of a process.
extern "C-unwind" fn enter_user_thread() {
    sched::finish_thread_start();
    exception::enter_user_mode_first();
}

/// Lets the current thread sleep. It wakes up early if it has to end.
#[doc(alias = "Sleep")]
pub fn sleep(timeout: Timeout) {
    let _ = sched::lock().sleep(timeout);
}
