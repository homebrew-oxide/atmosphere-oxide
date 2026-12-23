// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The running thread and the part of threads that is needed to run them.

use core::marker::PhantomData;
use core::ptr;
use core::sync::atomic::Ordering::Relaxed;
use core::sync::atomic::{AtomicI64, AtomicPtr, AtomicU32, AtomicU64};

use ams_kern_arch::context::ThreadContext;
use ams_kern_arch::exception::{ExceptionContext, ThreadFlags};
use ams_kern_arch::{SetOnce, cpu};
use ams_kern_core::address::{ProcessAddress, VirtualAddress};
use ams_kern_core::cpu::{CoreId, NUM_CORES};
use ams_kern_core::scheduler::{ProcessKey, ThreadKey, ThreadStatus};
use ams_svc::ThreadLocalRegion;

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
}

const _: () = assert!(core::mem::offset_of!(ThreadControl, context) == 0);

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
            key: AtomicU32::new(0),
            process: AtomicU32::new(0),
            dispatch_disables: AtomicU32::new(0),
            closed: AtomicU32::new(0),
            stack: AtomicU64::new(0),
            cpu_time: AtomicI64::new(0),
            region_address: AtomicU64::new(0),
            region: AtomicPtr::new(ptr::null_mut()),
        }
    }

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
        let index = self.process.load(Relaxed).checked_sub(1)?;
        Some(process::at(index as usize))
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
    }

    /// Prepares the thread that starts a core.
    pub(crate) fn initialize_running(&self, key: ThreadKey) {
        self.reset(
            key,
            &Start {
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

/// What a new thread runs with.
#[derive(Clone, Copy, Debug)]
pub struct Start {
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
