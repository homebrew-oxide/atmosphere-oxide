// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Threads of the kernel as threads of the host, of which one runs at a time.

use std::any::Any;
use std::cell::UnsafeCell;
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::ptr;
use std::sync::atomic::Ordering::SeqCst;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU8};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock, PoisonError};

use ams_kern_core::address::VirtualAddress;

use super::cpu;
use crate::exception::{ExceptionContext, ThreadFlags};

/// The floating point registers of a process.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C, align(16))]
pub struct FpuRegisters {
    pub v: [u128; 32],
    pub fpcr: u32,
    pub fpsr: u32,
}

/// What remains of a thread while it does not run.
#[repr(C)]
pub struct ThreadContext {
    turn: Mutex<Turn>,
    changed: Condvar,
    is_locked: AtomicBool,
    flags: AtomicU8,
    /// [`ThreadFlags::CALLING_SVC`]. Every call changes it, so it is no part of the
    /// others, which need atomic instructions.
    is_calling: AtomicBool,
    user: UnsafeCell<ExceptionContext>,
    fpu: UnsafeCell<FpuRegisters>,
}

// SAFETY: The cells are only accessed through pointers, and by a function whose
// callers promise that the thread does not run.
unsafe impl Sync for ThreadContext {}

enum Turn {
    /// The thread starts when it runs for the first time.
    New(Start),
    Waiting,
    Running,
}

#[derive(Clone, Copy)]
struct Start {
    function: extern "C-unwind" fn(usize, usize) -> !,
    entry: usize,
    argument: usize,
}

/// The thread that runs the simulation, and the error of another thread that it
/// has to report.
static SIMULATION: AtomicPtr<ThreadContext> = AtomicPtr::new(ptr::null_mut());
static FAILURE: Mutex<Option<Box<dyn Any + Send>>> = Mutex::new(None);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl ThreadContext {
    pub const fn new() -> Self {
        Self {
            turn: Mutex::new(Turn::Waiting),
            changed: Condvar::new(),
            is_locked: AtomicBool::new(false),
            flags: AtomicU8::new(0),
            is_calling: AtomicBool::new(false),
            user: UnsafeCell::new(ExceptionContext::EMPTY),
            fpu: UnsafeCell::new(FpuRegisters {
                v: [0; 32],
                fpcr: 0,
                fpsr: 0,
            }),
        }
    }

    /// Prepares the context of the thread that calls this. It becomes the one that
    /// runs the simulation, which continues when no other thread can run.
    pub fn initialize_running(&self) {
        *lock(&self.turn) = Turn::Running;
        self.is_locked.store(true, SeqCst);
        self.flags.store(0, SeqCst);
        self.is_calling.store(false, SeqCst);
        SIMULATION.store(ptr::from_ref(self).cast_mut(), SeqCst);
    }

    /// Prepares a thread that calls `start(entry, argument)`.
    ///
    /// # Safety
    ///
    /// The thread must not run, and this context must stay valid while it does.
    pub unsafe fn initialize_kernel(
        &self,
        _stack: VirtualAddress,
        start: extern "C-unwind" fn(usize, usize) -> !,
        entry: usize,
        argument: usize,
    ) {
        *lock(&self.turn) = Turn::New(Start {
            function: start,
            entry,
            argument,
        });
        self.is_locked.store(false, SeqCst);
        self.flags.store(0, SeqCst);
        self.is_calling.store(false, SeqCst);
    }

    /// Prepares a thread that calls `enter()` and then the function of
    /// [`set_user_mode`].
    ///
    /// # Safety
    ///
    /// As for [`initialize_kernel`](Self::initialize_kernel).
    pub unsafe fn initialize_user(
        &self,
        _stack: VirtualAddress,
        enter: extern "C-unwind" fn(),
        user: &ExceptionContext,
    ) {
        extern "C-unwind" fn start(enter: usize, _: usize) -> ! {
            // SAFETY: The number is the address of `enter` below.
            let enter = unsafe {
                std::mem::transmute::<*const (), extern "C-unwind" fn()>(
                    ptr::with_exposed_provenance(enter),
                )
            };
            enter();
            let run = USER_MODE.get().expect("the host has no user mode");
            // SAFETY: Interrupts are only disabled for the start.
            unsafe { cpu::enable_interrupts() };
            run()
        }
        // SAFETY: The caller promises that the thread does not run.
        unsafe { *self.user.get() = user.clone() };
        *lock(&self.turn) = Turn::New(Start {
            function: start,
            entry: (enter as *const ()).expose_provenance(),
            argument: 0,
        });
        self.is_locked.store(false, SeqCst);
        self.flags.store(0, SeqCst);
        self.is_calling.store(false, SeqCst);
        if user.is_64_bit() {
            self.set_flag(ThreadFlags::FPU_64_BIT);
        }
    }

    /// Returns where the registers of the process are, while the thread is in the
    /// kernel.
    pub fn frame(&self, _stack: VirtualAddress) -> *mut ExceptionContext {
        self.user.get()
    }

    /// Returns the floating point registers, which are always zero here.
    ///
    /// # Safety
    ///
    /// No core may run the thread while the result is in use.
    pub unsafe fn fpu(&self) -> *mut FpuRegisters {
        self.fpu.get()
    }

    /// Does nothing here.
    ///
    /// # Safety
    ///
    /// This is always safe here.
    pub unsafe fn restore_fpu(&self) {}

    pub fn flags(&self) -> ThreadFlags {
        let mut flags = ThreadFlags::from_bits_retain(self.flags.load(SeqCst));
        flags.set(ThreadFlags::CALLING_SVC, self.is_calling.load(SeqCst));
        flags
    }

    /// Sets [`ThreadFlags::CALLING_SVC`]. Only the thread itself does this.
    pub fn set_calling(&self, is_calling: bool) {
        self.is_calling.store(is_calling, SeqCst);
    }

    pub fn set_flag(&self, flag: ThreadFlags) {
        self.flags.fetch_or(flag.bits(), SeqCst);
    }

    pub fn clear_flag(&self, flag: ThreadFlags) {
        self.flags.fetch_and(!flag.bits(), SeqCst);
    }

    pub fn try_lock(&self) -> bool {
        !self.is_locked.swap(true, SeqCst)
    }

    /// # Safety
    ///
    /// The thread must not have run since it was locked.
    pub unsafe fn unlock(&self) {
        self.is_locked.store(false, SeqCst);
    }

    /// Does nothing here.
    ///
    /// # Safety
    ///
    /// This is always safe here.
    pub unsafe fn clone_fpu_modes(&self) {}

    /// Lets the thread run. The caller must wait for its own turn then.
    fn give_turn(&self) {
        let mut turn = lock(&self.turn);
        if let Turn::New(start) = *turn {
            let context = ptr::from_ref(self).expose_provenance();
            std::thread::spawn(move || run(ptr::with_exposed_provenance(context), start));
        }
        *turn = Turn::Running;
        self.changed.notify_all();
    }

    fn wait_for_turn(&self) {
        let mut turn = lock(&self.turn);
        while !matches!(*turn, Turn::Running) {
            turn = self
                .changed
                .wait(turn)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

static USER_MODE: OnceLock<fn() -> !> = OnceLock::new();

/// Sets what threads of processes run here instead of the program.
///
/// # Panics
///
/// Panics if this was called before with another function.
pub fn set_user_mode(run: fn() -> !) {
    let old = *USER_MODE.get_or_init(|| run);
    assert!(ptr::fn_addr_eq(old, run), "there is already a user mode");
}

fn run(context: *const ThreadContext, start: Start) {
    // SAFETY: The context of a thread stays valid while the thread runs.
    unsafe { cpu::set_thread_pointer(context) };
    let result = catch_unwind(AssertUnwindSafe(|| {
        let _interrupts = cpu::disable_interrupts();
        (start.function)(start.entry, start.argument)
    }));
    let Err(error) = result;
    *lock(&FAILURE) = Some(error);
    // SAFETY: The thread that runs the simulation waits for its turn, so its
    // context still exists.
    unsafe { &*SIMULATION.load(SeqCst) }.give_turn();
}

impl Default for ThreadContext {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for ThreadContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ThreadContext")
            .field("is_locked", &self.is_locked)
            .field("flags", &self.flags())
            .finish_non_exhaustive()
    }
}

/// Leaves the current thread and continues with another one.
///
/// The host does not need `stack`. An error in another thread continues in the
/// thread that runs the simulation.
///
/// # Safety
///
/// As on the console.
pub unsafe fn switch(
    from: *const ThreadContext,
    is_last: bool,
    _stack: VirtualAddress,
    next: extern "C-unwind" fn() -> *const ThreadContext,
) {
    // SAFETY: This is the context of the current thread.
    let from = unsafe { &*from };
    if !is_last {
        from.is_locked.store(false, SeqCst);
    }
    let next = next();
    // `next` may have named another thread as the current one.
    // SAFETY: This is still the context of this thread of the host.
    unsafe { cpu::set_thread_pointer(from) };
    if ptr::eq(from, next) {
        return;
    }
    *lock(&from.turn) = Turn::Waiting;
    // SAFETY: `next` returns a valid context.
    unsafe { &*next }.give_turn();
    if is_last {
        // The context can already belong to a new thread.
        loop {
            std::thread::park();
        }
    }
    from.wait_for_turn();
    if ptr::eq(from, SIMULATION.load(SeqCst))
        && let Some(error) = lock(&FAILURE).take()
    {
        resume_unwind(error);
    }
}
