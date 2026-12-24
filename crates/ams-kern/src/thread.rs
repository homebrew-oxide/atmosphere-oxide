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
use ams_kern_arch::{cpu, timer};
use ams_kern_base::cell::SchedulerCell;
use ams_kern_base::mutex::LightMutex;
use ams_kern_base::resource_limit::Reservation;
use ams_kern_base::slab::{self, KRef, Kind, Object, Slab, UniqueRef};
use ams_kern_base::thread::{self, NUM_BOOT_THREADS, Start, ThreadControl, UserFrame};
use ams_kern_base::{interrupt, sched};
use ams_kern_core::address::{PAGE_SIZE, ProcessAddress};
use ams_kern_core::cpu::Priority;
use ams_kern_core::memory::{Permission, State};
use ams_kern_core::resource::Resource;
use ams_kern_core::scheduler::{
    ProcessKey, Progress, RunState, Suspension, SyncKey, ThreadKey, ThreadParameters, Timeout,
};
use ams_kern_memory::pages::buffer::PageBuffer;
use ams_kern_memory::tables::KernelStack;
use ams_results::{Result, svc};
use ams_svc::aarch64::ThreadContext;
use ams_svc::lp64::LastThreadContext;
use ams_svc::{CreateProcessParameterFlag, ThreadActivity, ThreadLocalRegion};

use crate::exception::{self, permissions};
use crate::memory;
use crate::process::Process;
use crate::sync::{Places, WaitObjects};
use crate::worker::{self, Ending};
use crate::{current, debug, kernel, light_session, sync};

/// A thread.
#[derive(Debug)]
#[doc(alias = "KThread")]
pub struct Thread {
    /// The names in the scheduler.
    names: Option<(ThreadKey, SyncKey)>,
    process: Option<KRef<Process>>,
    stack: Option<KernelStack>,
    user_region: Option<ProcessAddress>,
    shadow_stack: Option<(ProcessAddress, PageBuffer)>,
    pub(crate) is_main: bool,
    is_listed: AtomicBool,
    reservation: Option<Reservation>,
    /// Held while something changes that a paused thread shows to others.
    #[doc(alias = "m_activity_pause_lock")]
    activity: LightMutex<()>,
    link: SchedulerCell<Option<KRef<Self>>>,
    /// What the thread sends over a light session, and then the reply.
    #[doc(alias = "SetLightSessionData")]
    pub(crate) light_message: SchedulerCell<light_session::Message>,
    wait_places: LightMutex<Places>,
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
        shadow_stack: None,
        is_main: false,
        is_listed: AtomicBool::new(false),
        reservation: None,
        activity: LightMutex::new(()),
        link: SchedulerCell::new(None),
        light_message: SchedulerCell::new([0; _]),
        wait_places: LightMutex::new(Places::EMPTY),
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
            if let Some((address, _page)) = self.shadow_stack.take() {
                process
                    .page_table()
                    .unmap(address, 1, State::SHADOW_STACK)
                    .expect("the shadow stack is mapped");
            }
            if let Some(address) = self.user_region.take() {
                process.free_thread_local_region(address);
            }
        }
        self.is_main = false;
        *self.is_listed.get_mut() = false;
        if let Some((key, _)) = self.names.take() {
            sched::lock().remove_thread(key);
        }
        self.stack = None;
        (self.reservation.take(), self.process.take())
    }
}

impl Thread {
    /// Reserves a thread for the limit of a process.
    pub(crate) fn reserve(process: &KRef<Process>) -> Result<Reservation> {
        Reservation::new(process.resource_limit(), Resource::Threads, 1).ok_or(svc::LIMIT_REACHED)
    }

    /// Creates another thread of the current process. It starts with the modes that
    /// the floating point unit has for the current thread.
    #[doc(alias = "CreateThread")]
    pub fn create(process: &KRef<Process>, start: &UserStart) -> Result<KRef<Self>> {
        const TIMEOUT: i64 = ams_svc::TICKS_PER_SECOND / 10;
        let timeout = Timeout::At(timer::tick() + TIMEOUT);
        let limit = process.resource_limit();
        let reservation = Reservation::new_until(limit, Resource::Threads, 1, timeout)
            .ok_or(svc::LIMIT_REACHED)?;
        let _state = process.lock_state();
        let thread = Self::new_user(process, reservation, start)?;
        // SAFETY: The thread cannot run before `publish`.
        unsafe { thread.control().context().clone_fpu_modes() };
        Ok(Self::publish(thread, process))
    }

    /// Creates a thread of a process, which needs [`publish`](Self::publish) then.
    #[doc(alias = "InitializeUserThread")]
    pub(crate) fn new_user(
        process: &KRef<Process>,
        reservation: Reservation,
        start: &UserStart,
    ) -> Result<UniqueRef<Self>> {
        let mut thread = Self::allocate(reservation)?;
        thread.process = Some(process.clone());
        let (address, region) = process.new_thread_local_region()?;
        thread.user_region = Some(address);
        if process
            .program()
            .flags
            .contains(CreateProcessParameterFlag::ENABLE_SHADOW_STACK)
        {
            let page = PageBuffer::new(memory::get()).ok_or(svc::OUT_OF_MEMORY)?;
            let address = process.page_table().map_physical(
                page.address(),
                1,
                PAGE_SIZE,
                State::SHADOW_STACK,
                Permission::USER_READ_WRITE,
            )?;
            thread.shadow_stack = Some((address, page));
        }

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
            memory::random(),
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
        Ok(thread)
    }

    #[doc(alias = "Register")]
    #[doc(alias = "RegisterThread")]
    pub(crate) fn publish(thread: UniqueRef<Self>, process: &Process) -> KRef<Self> {
        let thread = thread.share();
        process.add_thread(&thread);
        thread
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
        thread.stack = Some(KernelStack::new(memory::get())?);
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

    /// Returns whether the process has started with this thread.
    #[doc(alias = "IsDebugUnknown5")]
    pub fn is_main(&self) -> bool {
        self.is_main
    }

    pub fn is_termination_requested(&self) -> bool {
        self.control().status().is_termination_requested()
    }

    /// Finds a thread by its identifier.
    #[doc(alias = "GetThreadFromId")]
    pub fn from_id(id: u64) -> Option<KRef<Self>> {
        Self::slab().iter().find(|thread| thread.id() == id)
    }

    /// Finds a thread by its name in the scheduler.
    pub(crate) fn from_key(key: ThreadKey) -> Option<KRef<Self>> {
        Self::slab().get(key.index().checked_sub(NUM_BOOT_THREADS)?)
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

    /// Returns the list of what the thread waits for next, still without objects.
    /// Only the thread itself needs it, and only one at a time.
    pub fn wait_objects(&self) -> WaitObjects<'_> {
        WaitObjects::new(self.wait_places.lock())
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

    /// Fills `out` with the registers of the process, which must have paused the
    /// thread.
    #[doc(alias = "GetThreadContext3")]
    pub fn paused_context(&self, out: &mut ThreadContext) -> Result {
        let _activity = self.activity.lock();
        let scheduler = sched::lock();
        if !scheduler.is_suspend_requested(self.key(), Suspension::THREAD) {
            return Err(svc::INVALID_STATE);
        }
        if self.is_termination_requested() {
            *out = ThreadContext::default();
            return Ok(());
        }
        // SAFETY: The thread is paused, so it does not run while the scheduler is
        // locked. `set_activity` has waited for that with the same lock.
        unsafe { self.control().paused_context(out) };
        Ok(())
    }

    /// Returns the registers of the process, or `None` while the thread runs on
    /// another core. A thread of the kernel has none either.
    pub(crate) fn registers(&self) -> Option<ExceptionContext> {
        self.process.as_ref()?;
        if self.key() == thread::current().key() {
            return UserFrame::current().map(|frame| frame.read());
        }
        let scheduler = sched::lock();
        // SAFETY: The thread belongs to a process, and it does not run while the
        // scheduler is locked.
        (scheduler.is_stopped(self.key())).then(|| unsafe { self.control().frame().read() })
    }

    /// Returns how many bytes of its stack the thread has used so far.
    #[doc(alias = "GetKernelStackUsage")]
    pub(crate) fn stack_usage(&self) -> usize {
        self.stack.as_ref().map_or(0, KernelStack::usage)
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

/// The thread that a core ran before the current one.
#[derive(Clone, Copy, Debug)]
pub struct LastThread {
    pub context: LastThreadContext,
    pub local_region: ProcessAddress,
    /// Whether the thread is in a supervisor call.
    pub is_in_call: bool,
}

/// Returns what the current core ran before, if that belongs to the current
/// process.
#[doc(alias = "GetLastThreadInfo")]
pub fn last_thread() -> Result<LastThread> {
    let process = thread::current().process();
    let process = process.expect("the current thread has no process");
    let guard = sched::lock();
    let key = guard.last_thread(process.key(), cpu::current_core())?;
    let last = thread::at(key.index());
    Ok(LastThread {
        // SAFETY: The thread belongs to a process. It is the current one or does not
        // run while the scheduler is locked.
        context: unsafe { last.last_context() },
        local_region: last.user_region_address(),
        is_in_call: last.current_call().is_some(),
    })
}

/// Lets the current thread sleep. It wakes up early if it has to end.
#[doc(alias = "Sleep")]
pub fn sleep(timeout: Timeout) {
    let _ = sched::lock().sleep(timeout);
}
