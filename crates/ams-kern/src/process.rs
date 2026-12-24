// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Processes as objects.
//!
//! The mutexes of a process are locked in the order of its fields. A thread can
//! also lock the process that it debugs or creates, but only while it has no lock
//! of its own process.

use core::sync::atomic::Ordering::Relaxed;
use core::sync::atomic::{AtomicI32, AtomicU32, AtomicUsize};

use ams_kern_arch::cpu;
use ams_kern_arch::exception::ThreadFlags;
use ams_kern_base::cell::{SchedulerCell, Token};
use ams_kern_base::mutex::{LightMutex, LightMutexGuard, SpinMutex};
use ams_kern_base::process::ProcessControl;
use ams_kern_base::resource_limit::{Reservation, ResourceLimit};
use ams_kern_base::sched;
use ams_kern_base::slab::{KRef, Kind, Object, Slab};
use ams_kern_base::thread::{self, NUM_BOOT_THREADS, ThreadList};
use ams_kern_core::address::ProcessAddress;
use ams_kern_core::capabilities::{Capabilities, SvcSet};
use ams_kern_core::cpu::{CoreId, CoreMask, NUM_CORES, Priority};
use ams_kern_core::handle_table::{self, HandleTable};
use ams_kern_core::memory::{Permission, State};
use ams_kern_core::queue::Queue;
use ams_kern_core::resource::Resource;
use ams_kern_core::scheduler::{
    ProcessKey, RunState, Scheduler, Suspension, SyncKey, ThreadKey, Waiting,
};
use ams_kern_memory::pages::manager::Pool;
use ams_kern_memory::resource::SystemResource;
use ams_kern_memory::tables::{ProcessPageTable, ThreadLocalPages};
use ams_results::{Result, svc};
use ams_svc::{
    CreateProcessParameter, CreateProcessParameterFlag, DebugException, Handle, ProcessActivity,
    ProcessExitReason, ProcessState, ThreadLocalRegion,
};

use self::debugger::Debugger;
use crate::current;
use crate::debug::Event;
use crate::exception::permissions;
use crate::memory;
use crate::object::{FromObject, KernelObject};
use crate::thread::{Thread, UserStart};
use crate::worker::{self, Ending};

#[allow(unsafe_code)]
mod creation;
mod debugger;
pub mod mapped;

pub use creation::INITIAL_IDS;

/// The number of random values that a process can ask for.
const NUM_ENTROPY: usize = 4;

const PAGE_SIZE: usize = ams_kern_core::address::PAGE_SIZE;

/// A process.
#[derive(Debug)]
#[doc(alias = "KProcess")]
pub struct Process {
    /// Held while the process starts, ends or is paused.
    state_lock: LightMutex<()>,
    threads: LightMutex<ThreadList>,
    local_pages: ThreadLocalPages,
    page_table: ProcessPageTable,
    lifecycle: SchedulerCell<Lifecycle>,
    link: SchedulerCell<Option<KRef<Self>>>,
    handles: SpinMutex<HandleTable<KernelObject>>,
    mapped: LightMutex<Queue>,

    /// The names in the scheduler.
    names: Option<(ProcessKey, SyncKey)>,
    program: Program,
    capabilities: Capabilities,
    resource_limit: Option<KRef<ResourceLimit>>,
    pool: Pool,
    /// Where the page table has its memory from.
    resource: Option<SystemResource>,
    /// The memory for exceptions that the process handles.
    local_region: Option<(ProcessAddress, &'static ThreadLocalRegion)>,
    max_memory: usize,
    entropy: [u64; NUM_ENTROPY],
    is_immortal: bool,

    ideal_core: AtomicI32,
    main_stack_size: AtomicUsize,
    num_running_threads: AtomicU32,
    /// The size of the memory whose release was already announced.
    announced_memory: AtomicUsize,
}

/// What [`CreateProcessParameter`] says about the program.
#[derive(Clone, Copy, Debug)]
pub struct Program {
    pub name: [u8; 12],
    pub version: u32,
    pub id: u64,
    pub flags: CreateProcessParameterFlag,
    pub code_address: ProcessAddress,
    pub code_size: usize,
}

#[derive(Debug)]
struct Lifecycle {
    state: ProcessState,
    exit_tag: i64,
    is_suspended: bool,
    /// The event that a debugger gets when it attaches to a process that has
    /// crashed.
    #[doc(alias = "GetJitDebugInfo")]
    jit_debug: Option<Event>,
    #[doc(alias = "GetDebugObject")]
    debugger: Option<Debugger>,
}

impl Program {
    const EMPTY: Self = Self {
        name: [0; 12],
        version: 0,
        id: 0,
        flags: CreateProcessParameterFlag::empty(),
        code_address: ProcessAddress::NULL,
        code_size: 0,
    };
}

impl From<&CreateProcessParameter> for Program {
    fn from(parameter: &CreateProcessParameter) -> Self {
        Self {
            name: parameter.name,
            version: parameter.version,
            id: parameter.program_id,
            flags: parameter.flags,
            code_address: ProcessAddress::new(parameter.code_address),
            code_size: parameter.code_num_pages as usize * PAGE_SIZE,
        }
    }
}

impl Lifecycle {
    const EMPTY: Self = Self {
        state: ProcessState::CREATED,
        exit_tag: -1,
        is_suspended: false,
        jit_debug: None,
        debugger: None,
    };
}

impl Object for Process {
    const KIND: Kind = Kind::Process;
    const EMPTY: Self = Self {
        state_lock: LightMutex::new(()),
        threads: LightMutex::new(ThreadList::new()),
        local_pages: ThreadLocalPages::new(),
        page_table: ProcessPageTable::EMPTY,
        lifecycle: SchedulerCell::new(Lifecycle::EMPTY),
        link: SchedulerCell::new(None),
        handles: SpinMutex::new(HandleTable::new()),
        mapped: LightMutex::new(Queue::new()),
        names: None,
        program: Program::EMPTY,
        capabilities: Capabilities::EMPTY,
        resource_limit: None,
        pool: Pool::System,
        resource: None,
        local_region: None,
        max_memory: 0,
        entropy: [0; NUM_ENTROPY],
        is_immortal: false,
        ideal_core: AtomicI32::new(0),
        main_stack_size: AtomicUsize::new(0),
        num_running_threads: AtomicU32::new(0),
        announced_memory: AtomicUsize::new(0),
    };
    type Leftover = ();

    fn slab() -> &'static Slab<Self> {
        static SLAB: Slab<Process> = Slab::new();
        &SLAB
    }

    fn destroy(&mut self) {
        if let Some((address, _)) = self.local_region.take() {
            self.free_thread_local_region(address);
        }
        let limit = self.resource_limit.take();
        let limit = limit.map(|limit| (limit, self.used_own_memory() as i64));
        self.page_table.finalize();
        if self
            .resource
            .take()
            .is_some_and(|resource| resource.is_secure())
            && self.names.is_some()
        {
            let manager = memory::get().manager();
            manager.clear_optimized_process(self.id(), self.pool);
        }
        self.release_all_mapped();
        if let Some((limit, used)) = limit {
            let announced = *self.announced_memory.get_mut() as i64;
            limit.release_with_hint(Resource::PhysicalMemory, used, used - announced);
        }
        if let Some((key, _)) = self.names.take() {
            sched::lock().remove_process(key);
        }
        *self.lifecycle.get_mut() = Lifecycle::EMPTY;
        self.capabilities = Capabilities::EMPTY;
        self.program = Program::EMPTY;
        self.is_immortal = false;
        *self.ideal_core.get_mut() = 0;
        *self.main_stack_size.get_mut() = 0;
        *self.announced_memory.get_mut() = 0;
    }
}

/// What a process consists of.
impl Process {
    /// Returns the name in the scheduler.
    pub fn key(&self) -> ProcessKey {
        self.names.expect("the process is not set up").0
    }

    /// Returns the name of the object that is signaled when the state changes.
    pub fn object(&self) -> SyncKey {
        self.names.expect("the process is not set up").1
    }

    pub fn control(&self) -> &'static ProcessControl {
        ams_kern_base::process::at(self.key().index())
    }

    #[doc(alias = "GetProcessId")]
    pub fn id(&self) -> u64 {
        self.control().id()
    }

    pub fn program(&self) -> &Program {
        &self.program
    }

    #[doc(alias = "Is64Bit")]
    pub fn is_64_bit(&self) -> bool {
        self.program
            .flags
            .contains(CreateProcessParameterFlag::IS_64_BIT)
    }

    pub fn is_application(&self) -> bool {
        self.program
            .flags
            .contains(CreateProcessParameterFlag::IS_APPLICATION)
    }

    pub fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }

    #[doc(alias = "GetSvcPermissions")]
    pub fn allowed_calls(&self) -> &SvcSet {
        self.capabilities.calls()
    }

    pub fn physical_core_mask(&self) -> CoreMask {
        self.capabilities.physical_core_mask()
    }

    pub fn resource_limit(&self) -> &KRef<ResourceLimit> {
        self.resource_limit
            .as_ref()
            .expect("the process is not set up")
    }

    pub fn page_table(&self) -> &ProcessPageTable {
        &self.page_table
    }

    /// Returns the memory that the process shares with the kernel to handle
    /// exceptions.
    #[doc(alias = "GetProcessLocalRegionAddress")]
    #[doc(alias = "GetProcessLocalRegionHeapAddress")]
    pub fn local_region(&self) -> (ProcessAddress, &'static ThreadLocalRegion) {
        self.local_region.expect("the process is not set up")
    }

    #[doc(alias = "GetRandomEntropy")]
    pub fn entropy(&self) -> &[u64; NUM_ENTROPY] {
        &self.entropy
    }

    /// Returns the core for threads that do not choose one.
    #[doc(alias = "GetIdealCoreId")]
    pub fn ideal_core(&self) -> i32 {
        self.ideal_core.load(Relaxed)
    }

    pub fn set_ideal_core(&self, core: i32) {
        self.ideal_core.store(core, Relaxed);
    }

    #[doc(alias = "GetMainStackSize")]
    pub fn main_stack_size(&self) -> usize {
        self.main_stack_size.load(Relaxed)
    }

    /// Returns the size of the memory without the one for the page table.
    #[doc(alias = "GetUsedNonSystemUserPhysicalMemorySize")]
    pub fn used_own_memory(&self) -> usize {
        self.page_table.normal_memory_size() + self.program.code_size + self.main_stack_size()
    }

    /// Returns the size of the memory for the page table, as far as it counts for
    /// the limit.
    #[doc(alias = "GetRequiredSecureMemorySize")]
    fn used_secure_memory(&self) -> usize {
        match &self.resource {
            Some(SystemResource::Secure(resource)) => resource.required_secure_memory_size(),
            _ => 0,
        }
    }

    #[doc(alias = "GetUsedUserPhysicalMemorySize")]
    pub fn used_memory(&self) -> usize {
        self.used_own_memory() + self.used_secure_memory()
    }

    /// Returns how much memory the process can have, with what it already has.
    #[doc(alias = "GetTotalUserPhysicalMemorySize")]
    pub fn total_memory(&self) -> usize {
        let accounts = self.resource_limit().accounts();
        let free = accounts.free(Resource::PhysicalMemory) as usize;
        self.max_memory.min(self.used_memory() + free)
    }

    /// Returns the total without the memory for the page table.
    #[doc(alias = "GetTotalNonSystemUserPhysicalMemorySize")]
    pub fn total_own_memory(&self) -> usize {
        self.total_memory() - self.used_secure_memory()
    }

    /// Returns the size of the memory that only the page table of this process can
    /// use, and how much of it is in use.
    #[doc(alias = "GetTotalSystemResourceSize")]
    #[doc(alias = "GetUsedSystemResourceSize")]
    pub fn system_resource_sizes(&self) -> (usize, usize) {
        match &self.resource {
            Some(SystemResource::Secure(resource)) => (resource.size(), resource.used_size()),
            _ => (0, 0),
        }
    }

    /// Returns where the page table has its memory from.
    #[doc(alias = "GetSystemResource")]
    pub(crate) fn resource(&self) -> Option<&SystemResource> {
        self.resource.as_ref()
    }

    #[doc(alias = "GetMemoryPool")]
    pub fn pool(&self) -> Pool {
        self.pool
    }

    /// Finds a process by its identifier.
    #[doc(alias = "GetProcessFromId")]
    pub fn from_id(id: u64) -> Option<KRef<Self>> {
        Self::slab().iter().find(|process| process.id() == id)
    }
}

/// Handles.
impl Process {
    /// Returns the object behind a handle. Handles that always mean the current
    /// thread or process are allowed.
    #[doc(alias = "GetObject")]
    pub fn get<T: FromObject>(&self, handle: Handle) -> Result<T> {
        match T::from_pseudo_handle(handle) {
            Some(object) => Ok(object),
            None => self.get_without_pseudo_handle(handle),
        }
    }

    #[doc(alias = "GetObjectWithoutPseudoHandle")]
    pub fn get_without_pseudo_handle<T: FromObject>(&self, handle: Handle) -> Result<T> {
        let handles = self.handles.lock();
        handles
            .get(handle)
            .and_then(T::from_object)
            .ok_or(svc::INVALID_HANDLE)
    }

    /// Returns an object that the process can send to another one. Events for
    /// interrupts stay where they are.
    #[doc(alias = "GetObjectForIpcWithoutPseudoHandle")]
    pub(crate) fn get_for_message(&self, handle: Handle) -> Result<KernelObject> {
        let handles = self.handles.lock();
        match handles.get(handle) {
            None | Some(KernelObject::InterruptEvent(_)) => Err(svc::INVALID_HANDLE),
            Some(object) => Ok(object.clone()),
        }
    }

    pub fn add_handle(&self, object: KernelObject) -> Result<Handle> {
        self.handles.lock().add(object)
    }

    /// Reserves a handle for an object that does not exist yet.
    pub fn reserve_handle(&self) -> Result<handle_table::Reservation> {
        self.handles.lock().reserve()
    }

    pub fn unreserve_handle(&self, reservation: handle_table::Reservation) {
        self.handles.lock().unreserve(reservation);
    }

    /// Gives the object a reserved handle. This does nothing if the process has
    /// ended.
    pub fn register_handle(&self, reservation: handle_table::Reservation, object: KernelObject) {
        let _ = self.handles.lock().register(reservation, object);
    }

    /// Closes a handle.
    pub fn remove_handle(&self, handle: Handle) -> Result {
        let object = self.handles.lock().remove(handle);
        object.map(drop).ok_or(svc::INVALID_HANDLE)
    }

    /// Returns how many handles the process has, and how many it can have.
    pub fn handle_counts(&self) -> (usize, usize) {
        let handles = self.handles.lock();
        (handles.len(), handles.size())
    }

    /// Returns a handle by its position, which is less than the number of handles
    /// that the process can have.
    #[doc(alias = "GetObjectByIndex")]
    pub(crate) fn handle_at(&self, index: usize) -> Option<(Handle, KernelObject)> {
        let handles = self.handles.lock();
        let (handle, object) = handles.get_by_index(index)?;
        Some((handle, object.clone()))
    }

    #[doc(alias = "FinalizeHandleTable")]
    fn close_handles(&self) {
        self.handles.lock().close();
        let mut position = 0;
        loop {
            // The lock is only held for one object at a time.
            let object = self.handles.lock().take_closed(&mut position);
            if object.is_none() {
                return;
            }
        }
    }
}

/// Threads and their memory.
impl Process {
    pub(crate) fn add_thread(&self, thread: &Thread) {
        let mut threads = self.threads.lock();
        threads.push(thread.key());
        thread.set_listed();
        // A process can only be paused together with the threads in the list.
        let mut guard = sched::lock();
        let (scheduler, token) = guard.split();
        if self.lifecycle.borrow(token).is_suspended {
            scheduler.request_suspend(thread.key(), Suspension::PROCESS);
        }
    }

    pub(crate) fn remove_thread(&self, thread: ThreadKey) {
        self.threads.lock().remove(thread);
    }

    /// Calls `add` with the identifier of each thread, in the order in which they
    /// were created.
    #[doc(alias = "GetThreadList")]
    pub fn for_each_thread_id(&self, mut add: impl FnMut(u64) -> Result) -> Result {
        let threads = self.threads.lock();
        for control in threads.iter() {
            if let Some(thread) = Thread::slab().get(control.key().index() - NUM_BOOT_THREADS) {
                add(thread.id())?;
            }
        }
        Ok(())
    }

    /// Lets the other threads of the process wait while `run` looks at `thread`,
    /// which belongs to it.
    pub(crate) fn while_stopped<R>(&self, thread: &Thread, run: impl FnOnce() -> R) -> R {
        let _state = self.state_lock.lock();
        let threads = self.threads.lock();
        let current = thread::current().key();
        let others = || {
            let keys = threads.iter().map(|thread| thread.key());
            keys.filter(|&key| key != current)
        };
        {
            let mut scheduler = sched::lock();
            others().for_each(|key| scheduler.request_suspend(key, Suspension::BACKTRACE));
        }
        if thread.key() != current {
            sched::wait_until_stopped(thread.key());
        }
        let result = run();
        let mut scheduler = sched::lock();
        others().for_each(|key| scheduler.resume(key, Suspension::BACKTRACE));
        result
    }

    /// Reserves memory for a thread.
    #[doc(alias = "CreateThreadLocalRegion")]
    pub(crate) fn new_thread_local_region(
        &self,
    ) -> Result<(ProcessAddress, &'static ThreadLocalRegion)> {
        self.local_pages.create(&self.page_table)
    }

    #[doc(alias = "DeleteThreadLocalRegion")]
    pub(crate) fn free_thread_local_region(&self, address: ProcessAddress) {
        self.local_pages
            .delete(&self.page_table, address)
            .expect("the region belongs to the process");
    }

    #[doc(alias = "IncrementRunningThreadCount")]
    pub(crate) fn count_running_thread(&self) {
        self.num_running_threads.fetch_add(1, Relaxed);
    }

    /// Ends the process if the current thread is its last one.
    #[doc(alias = "DecrementRunningThreadCount")]
    pub(crate) fn release_running_thread(&self) {
        if self.num_running_threads.fetch_sub(1, Relaxed) == 1 {
            let _ = self.terminate(-1);
        }
    }

    /// Ends all threads but `except`, which can only be the current one.
    #[doc(alias = "TerminateChildren")]
    fn terminate_threads(&self, except: Option<ThreadKey>) -> Result {
        let is_other = |thread: ThreadKey| Some(thread) != except;
        {
            let threads = self.threads.lock();
            let mut scheduler = sched::lock();
            let pinned = scheduler.pinned_thread(self.key(), cpu::current_core());
            if except.is_some() && pinned == except {
                self.unpin_current_thread(&mut scheduler);
            }
            for thread in threads.iter() {
                let key = thread.key();
                if is_other(key) && scheduler.state(key) != RunState::Terminated {
                    scheduler.request_terminate(key);
                }
            }
        }
        loop {
            let next = {
                let threads = self.threads.lock();
                threads
                    .iter()
                    .filter(|thread| {
                        is_other(thread.key()) && thread.status().state() != RunState::Terminated
                    })
                    .find_map(|thread| Thread::slab().get(thread.key().index() - NUM_BOOT_THREADS))
            };
            let Some(thread) = next else {
                return Ok(());
            };
            thread.terminate()?;
        }
    }

    /// Keeps the current thread on its core, because it was interrupted while it
    /// had asked for that. It may do nothing but finish its work.
    #[doc(alias = "PinCurrentThread")]
    pub fn pin_current_thread(&self, scheduler: &mut Scheduler) {
        if scheduler.pin_current_thread() {
            let current = thread::current();
            let calls = permissions::pinned(self.allowed_calls(), &current.allowed_calls());
            current.set_allowed_calls(calls);
        }
    }

    #[doc(alias = "UnpinCurrentThread")]
    pub fn unpin_current_thread(&self, scheduler: &mut Scheduler) {
        scheduler.unpin_current_thread();
        let current = thread::current();
        let calls = permissions::unpinned(self.allowed_calls(), &current.allowed_calls());
        current.set_allowed_calls(calls);
    }
}

/// Start and end.
impl Process {
    /// Keeps the process from starting, ending and being paused.
    #[doc(alias = "GetStateLock")]
    pub(crate) fn lock_state(&self) -> LightMutexGuard<'_, ()> {
        self.state_lock.lock()
    }

    #[doc(alias = "ChangeState")]
    fn change_state(&self, scheduler: &mut Scheduler, token: &mut Token, state: ProcessState) {
        let lifecycle = self.lifecycle.borrow_mut(token);
        if lifecycle.state != state {
            lifecycle.state = state;
            scheduler.set_signaled(self.object(), true);
            if state == ProcessState::TERMINATED {
                self.signal_debugger(scheduler, token);
            }
        }
    }

    #[doc(alias = "GetState")]
    pub fn state(&self) -> ProcessState {
        self.lifecycle.borrow(sched::lock().split().1).state
    }

    /// Returns the number with which the process has ended, or -1.
    #[doc(alias = "GetExitTag")]
    pub fn exit_tag(&self) -> i64 {
        self.lifecycle.borrow(sched::lock().split().1).exit_tag
    }

    /// Starts the main thread of a new process.
    #[doc(alias = "Run")]
    pub fn run(this: &KRef<Self>, priority: Priority, stack_size: usize) -> Result {
        let _state = this.state_lock.lock();
        let state = this.state();
        let running = match state {
            ProcessState::CREATED => ProcessState::RUNNING,
            ProcessState::CREATED_ATTACHED => ProcessState::RUNNING_ATTACHED,
            _ => return Err(svc::INVALID_STATE),
        };
        let thread = Thread::reserve(this)?;

        let code_size = this.program.code_size;
        let total = stack_size
            .checked_add(code_size)
            .filter(|&total| total <= this.max_memory)
            .ok_or(svc::OUT_OF_MEMORY)?;
        let memory = Reservation::new(
            this.resource_limit(),
            Resource::PhysicalMemory,
            stack_size as i64,
        )
        .ok_or(svc::LIMIT_REACHED)?;

        let num_pages = stack_size / PAGE_SIZE;
        let stack = match num_pages {
            0 => None,
            _ => {
                let permission = Permission::USER_READ_WRITE;
                let stack = this
                    .page_table
                    .map_new(num_pages, State::STACK, permission)?;
                Some(stack)
            }
        };
        this.main_stack_size.store(stack_size, Relaxed);
        let stack_end = stack.map_or(ProcessAddress::NULL, |start| start + num_pages * PAGE_SIZE);
        this.page_table.set_max_heap_size(this.max_memory - total);
        let result = Self::start_main_thread(this, thread, priority, stack_end, state, running);
        if let Err(error) = result {
            if let Some(start) = stack {
                this.page_table
                    .unmap(start, num_pages, State::STACK)
                    .expect("the stack was just mapped");
            }
            this.main_stack_size.store(0, Relaxed);
            return Err(error);
        }
        // The process releases it at its end.
        memory.commit();
        Ok(())
    }

    fn start_main_thread(
        this: &KRef<Self>,
        reservation: Reservation,
        priority: Priority,
        stack: ProcessAddress,
        state: ProcessState,
        running: ProcessState,
    ) -> Result {
        let size = this.capabilities.handle_table_size();
        this.handles.lock().initialize(size as i32)?;
        let result = this
            .create_main_thread(this, reservation, priority, stack)
            .and_then(|thread| {
                this.set_state(running);
                Thread::run(&thread).inspect_err(|_| this.set_state(state))
            });
        match result {
            Ok(()) => {
                let mut guard = sched::lock();
                *this.link.borrow_mut(guard.split().1) = Some(this.clone());
            }
            Err(_) => this.close_handles(),
        }
        result
    }

    fn create_main_thread(
        &self,
        this: &KRef<Self>,
        thread: Reservation,
        priority: Priority,
        stack: ProcessAddress,
    ) -> Result<KRef<Thread>> {
        let reservation = self.reserve_handle()?;
        let handle = reservation.handle();
        let start = UserStart {
            entry: self.program.code_address,
            arguments: [0, u64::from(handle.0)],
            stack,
            priority,
            virtual_core: self.ideal_core() as usize,
        };
        let mut thread = Thread::new_user(this, thread, &start)?;
        thread.is_main = true;
        let thread = Thread::publish(thread, this);
        if let Some(region) = thread.control().user_region() {
            region.thread_handle.store(handle.0, Relaxed);
        }
        self.register_handle(reservation, KernelObject::Thread(thread.clone()));
        Ok(thread)
    }

    fn set_state(&self, state: ProcessState) {
        let mut guard = sched::lock();
        let (scheduler, token) = guard.split();
        self.change_state(scheduler, token, state);
    }

    /// Begins the end of the process. Returns false if that already happened.
    fn begin_end(&self, from: &[ProcessState], tag: i64) -> bool {
        let mut guard = sched::lock();
        let (scheduler, token) = guard.split();
        if !from.contains(&self.lifecycle.borrow(token).state) {
            return false;
        }
        self.change_state(scheduler, token, ProcessState::TERMINATING);
        self.lifecycle.borrow_mut(token).exit_tag = tag;
        true
    }

    #[doc(alias = "StartTermination")]
    fn end_threads(&self) -> Result {
        self.terminate_threads(Some(thread::current().key()))?;
        if !self.is_immortal {
            self.close_handles();
        }
        Ok(())
    }

    /// Lets the worker do what the current thread cannot.
    fn end_later(&self) {
        let mut guard = sched::lock();
        let (scheduler, token) = guard.split();
        worker::PROCESSES.push(scheduler, token, self);
    }

    #[doc(alias = "FinishTermination")]
    fn finish_end(&self) {
        if self.is_immortal {
            return;
        }
        let memory = self.used_own_memory();
        self.announced_memory.store(memory, Relaxed);
        self.resource_limit()
            .release_with_hint(Resource::PhysicalMemory, 0, memory as i64);

        let mut guard = sched::lock();
        let (scheduler, token) = guard.split();
        self.change_state(scheduler, token, ProcessState::TERMINATED);
        *self.link.borrow_mut(token) = None;
    }

    /// Ends the current process.
    #[doc(alias = "Exit")]
    pub fn exit_current(tag: i64) -> ! {
        const FROM: [ProcessState; 3] = [
            ProcessState::RUNNING,
            ProcessState::RUNNING_ATTACHED,
            ProcessState::DEBUG_BREAK,
        ];
        let this = current::process();
        let is_first = {
            let _state = this.state_lock.lock();
            this.begin_end(&FROM, tag)
        };
        if is_first {
            let _ = this.end_threads();
            this.end_later();
        }
        drop(this);
        Thread::exit_current()
    }

    /// Ends the process and waits until it has.
    #[doc(alias = "Terminate")]
    pub fn terminate(&self, tag: i64) -> Result {
        const FROM: [ProcessState; 4] = [
            ProcessState::RUNNING,
            ProcessState::RUNNING_ATTACHED,
            ProcessState::CRASHED,
            ProcessState::DEBUG_BREAK,
        ];
        let is_first = {
            let _state = self.state_lock.lock();
            if matches!(
                self.state(),
                ProcessState::CREATED | ProcessState::CREATED_ATTACHED
            ) {
                return Err(svc::INVALID_STATE);
            }
            self.begin_end(&FROM, tag)
        };
        if is_first {
            self.end_threads().inspect_err(|_| self.end_later())?;
            self.report_end(ProcessExitReason::TERMINATE_PROCESS);
            self.finish_end();
        }
        Ok(())
    }

    /// Fails if the state has not changed since the last call.
    #[doc(alias = "Reset")]
    pub fn reset(&self) -> Result {
        let _state = self.state_lock.lock();
        let mut guard = sched::lock();
        let (scheduler, token) = guard.split();
        if self.lifecycle.borrow(token).state == ProcessState::TERMINATED
            || !scheduler.is_signaled(self.object())
        {
            return Err(svc::INVALID_STATE);
        }
        scheduler.set_signaled(self.object(), false);
        Ok(())
    }

    /// Pauses all threads or lets them continue.
    #[doc(alias = "SetActivity")]
    pub fn set_activity(&self, activity: ProcessActivity) -> Result {
        let _state = self.state_lock.lock();
        let threads = self.threads.lock();
        let mut guard = sched::lock();
        let (scheduler, token) = guard.split();
        let lifecycle = self.lifecycle.borrow_mut(token);
        if matches!(
            lifecycle.state,
            ProcessState::TERMINATING | ProcessState::TERMINATED
        ) {
            return Err(svc::INVALID_STATE);
        }
        let is_paused = activity == ProcessActivity::PAUSED;
        if lifecycle.is_suspended == is_paused {
            return Err(svc::INVALID_STATE);
        }
        lifecycle.is_suspended = is_paused;
        for thread in threads.iter() {
            if is_paused {
                scheduler.request_suspend(thread.key(), Suspension::PROCESS);
            } else {
                scheduler.resume(thread.key(), Suspension::PROCESS);
            }
        }
        Ok(())
    }
}

/// Exceptions.
impl Process {
    /// Lets the current thread handle an exception, after all others that do.
    /// Returns false if it cannot, because it already handles one or has to end.
    #[doc(alias = "EnterUserException")]
    pub fn enter_user_exception(&self) -> bool {
        let key = self.key();
        let current = thread::current();
        let waiting = {
            let mut scheduler = sched::lock();
            if scheduler.exception_thread(key) == Some(current.key()) {
                return false;
            }
            scheduler.enter_user_exception(key)
        };
        match waiting {
            Ok(Waiting::Done) => true,
            Ok(Waiting::Parked) => {
                current.status().wait_result() != Err(svc::TERMINATION_REQUESTED)
            }
            Err(_) => false,
        }
    }

    /// Returns false if the current thread does not handle an exception.
    #[doc(alias = "LeaveUserException")]
    pub fn leave_user_exception(&self) -> bool {
        sched::lock().release_user_exception(self.key(), thread::current().key())
    }
}

impl Ending for Process {
    fn link(&self) -> &SchedulerCell<Option<KRef<Self>>> {
        &self.link
    }

    fn finish(object: KRef<Self>) {
        object
            .terminate_threads(None)
            .expect("nobody ends the worker");
        if !object.is_immortal {
            object.close_handles();
        }
        object.report_end(ProcessExitReason::EXIT_PROCESS);
        object.finish_end();
    }
}
