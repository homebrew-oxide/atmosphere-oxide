// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The running thread and the part of threads that is needed to run them.

use core::marker::PhantomData;
use core::ptr;
use core::sync::atomic::Ordering::Relaxed;
use core::sync::atomic::{AtomicBool, AtomicI64, AtomicPtr, AtomicU8, AtomicU32, AtomicU64};

use ams_kern_arch::context::{FpuRegisters, ThreadContext};
use ams_kern_arch::exception::{ExceptionContext, ThreadFlags};
use ams_kern_arch::{SetOnce, cpu};
use ams_kern_core::address::{ProcessAddress, VirtualAddress};
use ams_kern_core::capabilities::SvcSet;
use ams_kern_core::cpu::{CoreId, NUM_CORES};
use ams_kern_core::scheduler::{ProcessKey, ThreadKey, ThreadStatus};
use ams_svc::abi::Registers;
use ams_svc::lp64::LastThreadContext;
use ams_svc::{ThreadContextFlag, ThreadLocalRegion};

use crate::process::{self, ProcessControl};

/// The threads that start the cores, and then the idle threads. They exist
/// before there is memory for others.
pub const NUM_BOOT_THREADS: usize = 2 * NUM_CORES;

/// What a core needs of a thread in order to run it.
///
/// The thread pointer of a core points to one of these, because the context is
/// the first field.
#[derive(Debug)]
#[repr(C)]
pub struct ThreadControl {
    context: ThreadContext,
    status: ThreadStatus,
    id: AtomicU64,
    /// What the debugger of the process and the thread tell each other.
    pub debugger: DebuggerState,
    key: AtomicU32,
    /// One more than the index of the process, or zero.
    process: AtomicU32,
    pub(crate) dispatch_disables: AtomicU32,
    /// The first object on the list for [`crate::slab::destroy_closed`].
    pub(crate) closed: AtomicU32,
    stack: AtomicU64,
    pub(crate) cpu_time: AtomicI64,
    region_address: AtomicU64,
    region: AtomicPtr<ThreadLocalRegion>,
    allowed_calls: [AtomicU64; SvcSet::CAPACITY / 64],
    call: AtomicU8,
    /// The neighbours in the [`ThreadList`] with this thread, as one more than
    /// their index.
    previous: AtomicU32,
    next: AtomicU32,
}

const _: () = assert!(core::mem::offset_of!(ThreadControl, context) == 0);

#[derive(Debug)]
pub struct DebuggerState {
    /// Whether the debugger knows the thread.
    #[doc(alias = "m_debug_attached")]
    pub is_attached: AtomicBool,
    /// Whether the debugger has handled the last exception of the thread.
    #[doc(alias = "m_debug_exception_result")]
    pub is_exception_handled: AtomicBool,
}

static BOOT_THREADS: [ThreadControl; NUM_BOOT_THREADS] =
    [const { ThreadControl::new() }; NUM_BOOT_THREADS];
static THREADS: SetOnce<&'static [ThreadControl]> = SetOnce::new();

/// Provides the memory for all threads but the first [`NUM_BOOT_THREADS`].
pub fn set_table(threads: &'static [ThreadControl]) {
    THREADS.set(threads);
}

/// Returns the thread with an index in the scheduler.
///
/// # Panics
///
/// Panics if the table is smaller.
pub fn at(index: usize) -> &'static ThreadControl {
    match index.checked_sub(NUM_BOOT_THREADS) {
        None => &BOOT_THREADS[index],
        Some(index) => &THREADS.get().expect("there is no table of threads")[index],
    }
}

/// Returns the thread that starts the kernel on a core.
#[doc(alias = "GetMainThread")]
pub fn main_thread(core: CoreId) -> &'static ThreadControl {
    &BOOT_THREADS[core.index()]
}

/// Returns the thread that a core runs when there is nothing to do.
#[doc(alias = "GetIdleThread")]
pub fn idle_thread(core: CoreId) -> &'static ThreadControl {
    &BOOT_THREADS[NUM_CORES + core.index()]
}

/// Returns the thread that calls this.
///
/// # Panics
///
/// Panics before [`crate::sched::enter_kernel`].
#[doc(alias = "GetCurrentThread")]
#[inline]
pub fn current() -> &'static ThreadControl {
    let context = cpu::thread_pointer();
    assert!(!context.is_null(), "the core has no thread yet");
    // SAFETY: Only `set_current` and the switch set this pointer. It comes from a
    // `ThreadControl` in one of the tables, which are never freed.
    unsafe { &*context.cast() }
}

/// Changes which thread the current core runs.
///
/// # Safety
///
/// Only the code that switches threads can call this.
pub(crate) unsafe fn set_current(thread: &'static ThreadControl) {
    // SAFETY: The table lives forever, and the caller knows that the thread runs
    // here.
    unsafe { cpu::set_thread_pointer(thread.context_pointer()) };
}

impl ThreadControl {
    pub const fn new() -> Self {
        Self {
            context: ThreadContext::new(),
            status: ThreadStatus::new(CoreId::FIRST),
            id: AtomicU64::new(0),
            debugger: DebuggerState {
                is_attached: AtomicBool::new(false),
                is_exception_handled: AtomicBool::new(false),
            },
            key: AtomicU32::new(0),
            process: AtomicU32::new(0),
            dispatch_disables: AtomicU32::new(0),
            closed: AtomicU32::new(0),
            stack: AtomicU64::new(0),
            cpu_time: AtomicI64::new(0),
            region_address: AtomicU64::new(0),
            region: AtomicPtr::new(ptr::null_mut()),
            allowed_calls: [const { AtomicU64::new(0) }; SvcSet::CAPACITY / 64],
            call: AtomicU8::new(0),
            previous: AtomicU32::new(0),
            next: AtomicU32::new(0),
        }
    }

    /// The offset of the address of the thread local region, for the exception
    /// vectors.
    pub const USER_REGION_ADDRESS_OFFSET: usize = core::mem::offset_of!(Self, region_address);

    pub fn context(&self) -> &ThreadContext {
        &self.context
    }

    /// Returns a pointer that is also valid for the rest of this value.
    pub(crate) fn context_pointer(&'static self) -> *const ThreadContext {
        ptr::from_ref(self).cast()
    }

    pub fn status(&self) -> &ThreadStatus {
        &self.status
    }

    /// Returns the number that no other thread ever had.
    #[doc(alias = "GetId")]
    pub fn id(&self) -> u64 {
        self.id.load(Relaxed)
    }

    /// Returns the name of the thread in the scheduler.
    ///
    /// # Panics
    ///
    /// Panics if there never was a thread here.
    pub fn key(&self) -> ThreadKey {
        ThreadKey::from_raw(self.key.load(Relaxed)).expect("the thread has no key")
    }

    /// Returns the process of the thread, or `None` if it only runs in the
    /// kernel.
    #[doc(alias = "GetOwnerProcess")]
    pub fn process(&self) -> Option<&'static ProcessControl> {
        self.process_index().map(process::at)
    }

    /// Returns the index of the process in the scheduler.
    pub fn process_index(&self) -> Option<usize> {
        let index = self.process.load(Relaxed).checked_sub(1)?;
        Some(index as usize)
    }

    /// Returns the ticks for which the thread has run, up to the last switch.
    pub fn cpu_time(&self) -> i64 {
        self.cpu_time.load(Relaxed)
    }

    /// Returns the end of the stack for the kernel.
    #[doc(alias = "GetKernelStackTop")]
    pub fn stack(&self) -> VirtualAddress {
        VirtualAddress::new(self.stack.load(Relaxed))
    }

    #[doc(alias = "GetThreadLocalRegionAddress")]
    pub fn user_region_address(&self) -> ProcessAddress {
        ProcessAddress::new(self.region_address.load(Relaxed))
    }

    /// Returns the memory that the thread shares with its process.
    #[doc(alias = "GetThreadLocalRegionHeapAddress")]
    pub fn user_region(&self) -> Option<&ThreadLocalRegion> {
        // SAFETY: The pointer is null or comes from a reference that is valid as
        // long as the thread exists, see `Start`.
        unsafe { self.region.load(Relaxed).as_ref() }
    }

    /// Returns the supervisor calls that the thread can make at the moment.
    #[doc(alias = "svc_access_flags")]
    pub fn allowed_calls(&self) -> SvcSet {
        SvcSet::from_words(self.allowed_calls.each_ref().map(|word| word.load(Relaxed)))
    }

    pub fn is_call_allowed(&self, id: u8) -> bool {
        let word = self.allowed_calls.get(usize::from(id / 64));
        word.is_some_and(|word| word.load(Relaxed) & 1 << (id % 64) != 0)
    }

    pub fn set_allowed_calls(&self, calls: SvcSet) {
        for (word, new) in self.allowed_calls.iter().zip(calls.to_words()) {
            word.store(new, Relaxed);
        }
    }

    pub fn set_call(&self, id: u8) {
        self.call.store(id, Relaxed);
    }

    /// Returns where the registers of the process are while the thread is in the
    /// kernel. Only threads of a process have them.
    ///
    /// Only the thread itself can access them, or another one that keeps it from
    /// running.
    pub fn frame(&self) -> *mut ExceptionContext {
        self.context.frame(self.stack())
    }

    /// Fills `out` with the registers that the process knows, for another thread of
    /// it.
    ///
    /// # Safety
    ///
    /// The thread must belong to a process, and it must not run before this
    /// returns.
    pub unsafe fn paused_context(&self, out: &mut ams_svc::aarch64::ThreadContext) {
        // SAFETY: As the caller promises.
        let (frame, fpu) = unsafe { self.registers() };
        frame.paused_context(self.context.flags(), fpu, out);
    }

    /// Fills `out` with the registers of the process for its debugger.
    ///
    /// # Safety
    ///
    /// As for [`paused_context`](Self::paused_context).
    pub unsafe fn debug_context(
        &self,
        parts: ThreadContextFlag,
        out: &mut ams_svc::aarch64::ThreadContext,
    ) {
        // SAFETY: As the caller promises.
        let (frame, fpu) = unsafe { self.registers() };
        frame.debug_context(fpu, parts, self.current_call(), out);
    }

    /// Returns where the process was.
    ///
    /// # Safety
    ///
    /// As for [`paused_context`](Self::paused_context).
    pub unsafe fn last_context(&self) -> LastThreadContext {
        // SAFETY: As the caller promises.
        unsafe { self.registers() }.0.last_thread_context()
    }

    /// Changes the registers of the process.
    ///
    /// # Safety
    ///
    /// As for [`paused_context`](Self::paused_context).
    pub unsafe fn set_debug_context(
        &self,
        context: &ams_svc::aarch64::ThreadContext,
        parts: ThreadContextFlag,
    ) {
        // SAFETY: As the caller promises.
        let (frame, fpu) = unsafe { self.registers() };
        frame.set_debug_context(fpu, context, parts);
    }

    /// Returns the number of the supervisor call in which the thread is.
    #[doc(alias = "IsCallingSvc")]
    #[doc(alias = "GetSvcId")]
    pub fn current_call(&self) -> Option<u8> {
        let is_call = self.context.flags().contains(ThreadFlags::CALLING_SVC);
        is_call.then(|| self.call.load(Relaxed))
    }

    /// # Safety
    ///
    /// As for [`paused_context`](Self::paused_context), and there must be no other
    /// reference to the registers.
    #[allow(clippy::mut_from_ref)]
    unsafe fn registers(&self) -> (&mut ExceptionContext, &mut FpuRegisters) {
        // SAFETY: The caller promises that nobody else accesses the frame.
        let frame = unsafe { &mut *self.frame() };
        // SAFETY: As above.
        let fpu = unsafe { self.context.fpu() };
        // SAFETY: As above.
        (frame, unsafe { &mut *fpu })
    }

    fn reset(&self, key: ThreadKey, start: &Start) {
        self.key.store(key.to_raw(), Relaxed);
        self.process.store(
            start
                .process
                .map_or(0, |process| process.index() as u32 + 1),
            Relaxed,
        );
        self.dispatch_disables.store(1, Relaxed);
        self.closed.store(0, Relaxed);
        self.stack.store(start.stack.get(), Relaxed);
        self.cpu_time.store(0, Relaxed);
        let (address, region) = match start.user_region {
            Some((address, region)) => (address, ptr::from_ref(region).cast_mut()),
            None => (ProcessAddress::NULL, ptr::null_mut()),
        };
        self.region_address.store(address.get(), Relaxed);
        self.region.store(region, Relaxed);
        self.id.store(start.id, Relaxed);
        self.debugger.is_attached.store(false, Relaxed);
        self.debugger.is_exception_handled.store(false, Relaxed);
        self.set_allowed_calls(SvcSet::EMPTY);
        self.call.store(0, Relaxed);
    }

    /// Prepares the thread that starts a core.
    pub(crate) fn initialize_running(&self, key: ThreadKey) {
        self.reset(
            key,
            &Start {
                id: key.index() as u64,
                stack: VirtualAddress::NULL,
                process: None,
                user_region: None,
            },
        );
        self.context.initialize_running();
    }

    /// Gives an idle thread its key. Its context is not used on the console.
    pub(crate) fn initialize_idle(&self, key: ThreadKey) {
        self.key.store(key.to_raw(), Relaxed);
        self.id.store(key.index() as u64, Relaxed);
        self.dispatch_disables.store(1, Relaxed);
    }

    /// Prepares a thread that runs `entry` in the kernel.
    ///
    /// The thread must be new in the scheduler, and runs after
    /// [`Scheduler::start_thread`](ams_kern_core::scheduler::Scheduler::start_thread).
    ///
    /// # Safety
    ///
    /// Nobody else may prepare or run this thread, and `start` must be as
    /// described there.
    pub unsafe fn initialize_kernel(
        &self,
        key: ThreadKey,
        start: &Start,
        entry: fn(usize) -> !,
        argument: usize,
    ) {
        self.reset(key, start);
        let entry = (entry as *const ()).expose_provenance();
        // SAFETY: The caller promises that the thread does not run and that the
        // stack is its own.
        unsafe {
            self.context
                .initialize_kernel(start.stack, start_kernel_thread, entry, argument);
        }
    }

    /// Prepares a thread that calls `enter` and then continues in the process
    /// with the registers in `user`.
    ///
    /// `enter` runs with interrupts disabled. It has to call
    /// [`crate::sched::finish_thread_start`] and to do the work that threads do
    /// before they return to a process.
    ///
    /// # Safety
    ///
    /// As for [`initialize_kernel`](Self::initialize_kernel).
    pub unsafe fn initialize_user(
        &self,
        key: ThreadKey,
        start: &Start,
        enter: extern "C-unwind" fn(),
        user: &ExceptionContext,
    ) {
        self.reset(key, start);
        // SAFETY: As above.
        unsafe { self.context.initialize_user(start.stack, enter, user) };
    }
}

impl Default for ThreadControl {
    fn default() -> Self {
        Self::new()
    }
}

/// The registers of the process that the current thread has left.
#[derive(Debug)]
pub struct UserFrame {
    frame: *mut ExceptionContext,
}

impl UserFrame {
    /// Returns the registers for the current thread, or `None` if it is not a
    /// thread of a process.
    #[doc(alias = "GetExceptionContext")]
    pub fn current() -> Option<Self> {
        let current = current();
        let has_process = current.process.load(Relaxed) != 0;
        has_process.then(|| Self {
            frame: current.frame(),
        })
    }

    pub fn read(&self) -> ExceptionContext {
        // SAFETY: The frame has a value since the thread started. This is the only
        // thread that accesses it, because it is running, and it never keeps a
        // reference.
        unsafe { self.frame.read() }
    }

    pub fn write(&self, registers: &ExceptionContext) {
        // SAFETY: As above.
        unsafe { self.frame.write(registers.clone()) };
    }

    pub fn is_64_bit(&self) -> bool {
        // SAFETY: As above.
        let psr = unsafe { (*self.frame).psr };
        psr & ExceptionContext::PSR_AARCH32 == 0
    }

    /// Returns the first registers, which have the parameters of a call.
    pub fn arguments(&self) -> Registers {
        // SAFETY: As above.
        let x = unsafe { &(*self.frame).x };
        // A build for the size would call `memcpy` for anything shorter.
        [x[0], x[1], x[2], x[3], x[4], x[5], x[6], x[7]]
    }

    /// Stores the results of a call, and clears what the call may have changed.
    pub fn finish_call(&self, results: &Registers) {
        let is_64_bit = self.is_64_bit();
        // SAFETY: As above, and the reference ends with this function.
        let frame = unsafe { &mut *self.frame };
        let [x0, x1, x2, x3, x4, x5, x6, x7] = *results;
        (frame.x[0], frame.x[1], frame.x[2], frame.x[3]) = (x0, x1, x2, x3);
        (frame.x[4], frame.x[5], frame.x[6], frame.x[7]) = (x4, x5, x6, x7);
        if is_64_bit {
            frame.x[results.len()..18].fill(0);
        }
        // From here on, a debugger does not show the instruction of the call.
        frame.write = 1;
    }

    /// Lets the process make the call again when it continues, unless a debugger has
    /// chosen another place.
    #[doc(alias = "SetPreviousProgramCounter")]
    pub fn repeat_call(&self) {
        // SAFETY: As above, and the reference ends with this function.
        let frame = unsafe { &mut *self.frame };
        if frame.write == 0 {
            frame.pc -= frame.call_size();
            frame.write = 1;
        }
    }

    /// Sets whether the processor stops after one instruction, if it does that at
    /// all.
    pub fn set_step(&self, is_enabled: bool) {
        // SAFETY: As above.
        let psr = unsafe { &mut (*self.frame).psr };
        if is_enabled {
            *psr |= ExceptionContext::PSR_STEP;
        } else {
            *psr &= !ExceptionContext::PSR_STEP;
        }
    }
}

/// Threads in the order in which they were added. Each can only be in one list.
#[derive(Debug, Default)]
pub struct ThreadList {
    first: u32,
    last: u32,
}

impl ThreadList {
    pub const fn new() -> Self {
        Self { first: 0, last: 0 }
    }

    pub fn is_empty(&self) -> bool {
        self.first == 0
    }

    pub fn push(&mut self, thread: ThreadKey) {
        let name = thread.index() as u32 + 1;
        let control = at(thread.index());
        control.previous.store(self.last, Relaxed);
        control.next.store(0, Relaxed);
        match self.last {
            0 => self.first = name,
            last => at(last as usize - 1).next.store(name, Relaxed),
        }
        self.last = name;
    }

    /// Removes a thread, which must be in this list.
    pub fn remove(&mut self, thread: ThreadKey) {
        let control = at(thread.index());
        let (previous, next) = (control.previous.load(Relaxed), control.next.load(Relaxed));
        match previous {
            0 => self.first = next,
            previous => at(previous as usize - 1).next.store(next, Relaxed),
        }
        match next {
            0 => self.last = previous,
            next => at(next as usize - 1).previous.store(previous, Relaxed),
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &'static ThreadControl> {
        let get = |name: u32| Some(at(name.checked_sub(1)? as usize));
        core::iter::successors(get(self.first), move |thread| {
            get(thread.next.load(Relaxed))
        })
    }
}

/// What a new thread runs with.
#[derive(Clone, Copy, Debug)]
pub struct Start {
    /// A number that no other thread ever had.
    pub id: u64,
    /// The end of a stack that only the thread uses until it has ended.
    pub stack: VirtualAddress,
    pub process: Option<ProcessKey>,
    /// The address of the thread local region in the process, and the same memory
    /// in the kernel. It must stay mapped until the thread has ended.
    pub user_region: Option<(ProcessAddress, &'static ThreadLocalRegion)>,
}

extern "C-unwind" fn start_kernel_thread(entry: usize, argument: usize) -> ! {
    // SAFETY: The number is the address of a function of this type, see
    // `initialize_kernel`.
    let entry = unsafe {
        core::mem::transmute::<*const (), fn(usize) -> !>(ptr::with_exposed_provenance(entry))
    };
    crate::sched::finish_thread_start();
    // SAFETY: Only the switch to this thread disabled them.
    unsafe { cpu::enable_interrupts() };
    entry(argument)
}

/// Sets a flag of the current thread until this is dropped.
#[derive(Debug)]
#[must_use = "the flag is cleared when this is dropped"]
pub struct FlagGuard {
    flag: ThreadFlags,
    not_send: PhantomData<*const ()>,
}

impl FlagGuard {
    /// Tells the interrupt handler that the current thread is in the middle of
    /// maintenance of the TLB or of a cache.
    #[doc(alias = "SetInTlbMaintenanceOperation")]
    #[doc(alias = "SetInCacheMaintenanceOperation")]
    pub fn new(flag: ThreadFlags) -> Self {
        current().context.set_flag(flag);
        Self {
            flag,
            not_send: PhantomData,
        }
    }
}

impl Drop for FlagGuard {
    fn drop(&mut self) {
        current().context.clear_flag(self.flag);
    }
}
