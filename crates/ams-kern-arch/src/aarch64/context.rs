// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The registers of threads and the switch between them.

use core::arch::{asm, naked_asm};
use core::cell::UnsafeCell;
use core::fmt;
use core::mem::offset_of;
use core::sync::atomic::Ordering::{Acquire, Relaxed, Release};
use core::sync::atomic::{AtomicBool, AtomicU8};

use ams_kern_core::address::{PAGE_SIZE, VirtualAddress};

use super::cpu;
use super::registers::{read_register, write_register};
use crate::exception::{ExceptionContext, ThreadFlags};

/// Loads or stores pairs of vector registers of the process that has used them
/// last. Each pair has its place in the array at `base`.
macro_rules! access_fpu {
    ($instruction:literal, $base:expr, $(($first:literal $second:literal))+) => {
        // SAFETY: The array belongs to the current thread and has a place for each
        // register. The kernel does not use them itself.
        unsafe {
            asm!(
                ".arch_extension fp",
                ".arch_extension simd",
                $(concat!(
                    $instruction, " q", $first, ", q", $second, ", [{base}, #16*", $first, "]"
                ),)+
                base = in(reg) $base,
                options(nostack, preserves_flags),
            )
        }
    };
}

/// The registers that a function must not change.
#[repr(C)]
struct CalleeSaved {
    /// `x19` to `x30`.
    x: [u64; 12],
    sp: u64,
}

impl CalleeSaved {
    const EMPTY: Self = Self { x: [0; 12], sp: 0 };
}

/// The floating point registers of a process.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C, align(16))]
pub struct FpuRegisters {
    /// Processes in the AArch32 state only have the first half.
    pub v: [u128; 32],
    pub fpcr: u32,
    pub fpsr: u32,
}

/// What remains of a thread while it does not run.
///
/// The pointer that a core has for its current thread points to this. The rest
/// of the kernel can have more data of the thread behind it.
#[doc(alias = "KThreadContext")]
#[repr(C)]
pub struct ThreadContext {
    registers: UnsafeCell<CalleeSaved>,
    /// Whether a core runs the thread or is about to.
    is_locked: AtomicBool,
    flags: AtomicU8,
    /// [`ThreadFlags::CALLING_SVC`]. Every call changes it, so it is no part of the
    /// others, which need atomic instructions.
    is_calling: AtomicBool,
    fpu: UnsafeCell<FpuRegisters>,
}

const _: () = {
    assert!(offset_of!(ThreadContext, registers) == 0);
    assert!(offset_of!(ThreadContext, is_locked) == 0x68);
    assert!(offset_of!(CalleeSaved, sp) == 0x60);
};

// SAFETY: The cells are only accessed by the core that has locked the context,
// or by functions whose callers promise that no core runs the thread.
unsafe impl Sync for ThreadContext {}

impl ThreadContext {
    pub const fn new() -> Self {
        Self {
            registers: UnsafeCell::new(CalleeSaved::EMPTY),
            is_locked: AtomicBool::new(false),
            flags: AtomicU8::new(0),
            is_calling: AtomicBool::new(false),
            fpu: UnsafeCell::new(FpuRegisters {
                v: [0; 32],
                fpcr: 0,
                fpsr: 0,
            }),
        }
    }

    /// Prepares the context of a thread that already runs, like the ones that
    /// start the kernel.
    pub fn initialize_running(&self) {
        self.is_locked.store(true, Relaxed);
        self.flags.store(0, Relaxed);
        self.is_calling.store(false, Relaxed);
    }

    /// Prepares a thread that calls `start(entry, argument)` with interrupts
    /// disabled.
    ///
    /// # Safety
    ///
    /// The thread must not run. `stack` must be the end of a stack that only it
    /// uses.
    #[doc(alias = "SetupStackForSupervisorModeThreadStarter")]
    pub unsafe fn initialize_kernel(
        &self,
        stack: VirtualAddress,
        start: extern "C-unwind" fn(usize, usize) -> !,
        entry: usize,
        argument: usize,
    ) {
        let mut registers = CalleeSaved::EMPTY;
        registers.x[0] = start as usize as u64;
        registers.x[1] = entry as u64;
        registers.x[2] = argument as u64;
        registers.x[11] = kernel_thread_start as *const () as u64;
        registers.sp = stack.align_down(16).get();
        // SAFETY: The caller promises that the thread does not run.
        unsafe { self.reset(registers) };
    }

    /// Prepares a thread that calls `start()` with interrupts disabled, and then
    /// continues in the process with `user`.
    ///
    /// # Safety
    ///
    /// As for [`initialize_kernel`](Self::initialize_kernel).
    #[doc(alias = "SetupStackForUserModeThreadStarter")]
    pub unsafe fn initialize_user(
        &self,
        stack: VirtualAddress,
        start: extern "C-unwind" fn(),
        user: &ExceptionContext,
    ) {
        let frame = self.frame(stack);
        // SAFETY: The end of the stack has space for this, and nobody else uses
        // the stack.
        unsafe { frame.write(user.clone()) };
        let mut registers = CalleeSaved::EMPTY;
        registers.x[0] = start as usize as u64;
        registers.x[11] = user_thread_start as *const () as u64;
        registers.sp = frame.expose_provenance() as u64;
        // SAFETY: As above.
        unsafe { self.reset(registers) };
        if user.is_64_bit() {
            self.set_flag(ThreadFlags::FPU_64_BIT);
        }
    }

    /// Returns where the registers of the process are, while the thread is in the
    /// kernel. That is at the end of its kernel stack.
    #[doc(alias = "GetExceptionContext")]
    pub fn frame(&self, stack: VirtualAddress) -> *mut ExceptionContext {
        let end = stack.align_down(16).get() as usize;
        core::ptr::with_exposed_provenance_mut(end - size_of::<ExceptionContext>())
    }

    /// # Safety
    ///
    /// The thread must not run.
    unsafe fn reset(&self, registers: CalleeSaved) {
        // SAFETY: The caller promises that nobody uses the context.
        unsafe { *self.registers.get() = registers };
        // SAFETY: As above.
        unsafe { self.fpu.get().write_bytes(0, 1) };
        self.flags.store(0, Relaxed);
        self.is_calling.store(false, Relaxed);
        self.is_locked.store(false, Release);
    }

    pub fn flags(&self) -> ThreadFlags {
        let mut flags = ThreadFlags::from_bits_retain(self.flags.load(Relaxed));
        flags.set(ThreadFlags::CALLING_SVC, self.is_calling.load(Relaxed));
        flags
    }

    /// Sets [`ThreadFlags::CALLING_SVC`]. Only the thread itself does this.
    pub fn set_calling(&self, is_calling: bool) {
        self.is_calling.store(is_calling, Relaxed);
    }

    pub fn set_flag(&self, flag: ThreadFlags) {
        self.flags.fetch_or(flag.bits(), Relaxed);
    }

    pub fn clear_flag(&self, flag: ThreadFlags) {
        self.flags.fetch_and(!flag.bits(), Relaxed);
    }

    /// Tries to become the core that runs the thread. This fails until the core
    /// that ran it before has saved the registers.
    pub fn try_lock(&self) -> bool {
        self.is_locked
            .compare_exchange(false, true, Acquire, Relaxed)
            .is_ok()
    }

    /// Gives up a context that was locked with [`try_lock`](Self::try_lock).
    ///
    /// # Safety
    ///
    /// The thread must not have run since then.
    pub unsafe fn unlock(&self) {
        self.is_locked.store(false, Release);
    }

    /// Returns the floating point registers.
    ///
    /// # Safety
    ///
    /// No core may run the thread while the result is in use.
    pub unsafe fn fpu(&self) -> *mut FpuRegisters {
        self.fpu.get()
    }

    /// Copies the modes of the floating point unit from the current thread, for a
    /// new thread of the same process.
    ///
    /// # Safety
    ///
    /// The thread of this context must not run yet.
    #[doc(alias = "CloneFpuStatus")]
    pub unsafe fn clone_fpu_modes(&self) {
        let _interrupts = cpu::disable_interrupts();
        let (fpcr, fpsr) = if is_fpu_enabled() {
            read_fpu_modes()
        } else {
            // SAFETY: The context of the current thread is valid.
            let current = unsafe { &*cpu::thread_pointer() };
            // SAFETY: Only this thread changes its registers.
            let fpu = unsafe { &*current.fpu.get() };
            (fpu.fpcr, fpu.fpsr)
        };
        // SAFETY: The caller promises that nobody uses the context.
        let fpu = unsafe { &mut *self.fpu.get() };
        fpu.fpcr = fpcr;
        fpu.fpsr = fpsr;
    }

    /// Saves the floating point registers, if the process has used them since the
    /// last switch. The values that a call to the kernel can change are not
    /// saved during a call.
    ///
    /// # Safety
    ///
    /// This must be the context of the current thread, and interrupts must be
    /// disabled.
    unsafe fn save_fpu(&self) {
        if !is_fpu_enabled() {
            return;
        }
        let flags = self.flags();
        let is_call = flags.contains(ThreadFlags::CALLING_SVC)
            && !flags.contains(ThreadFlags::IN_USER_EXCEPTION_HANDLER);
        // SAFETY: Only this thread uses its registers.
        let fpu = unsafe { &mut *self.fpu.get() };
        let base = fpu.v.as_mut_ptr();
        match (flags.contains(ThreadFlags::FPU_64_BIT), is_call) {
            (true, true) => access_fpu!("stp", base, (8 9) (10 11) (12 13) (14 15)),
            (true, false) => {
                access_fpu!("stp", base, (0 1) (2 3) (4 5) (6 7) (8 9) (10 11) (12 13) (14 15) (16 17) (18 19) (20 21) (22 23) (24 25) (26 27) (28 29) (30 31));
            }
            (false, true) => access_fpu!("stp", base, (4 5) (6 7)),
            (false, false) => {
                access_fpu!("stp", base, (0 1) (2 3) (4 5) (6 7) (8 9) (10 11) (12 13) (14 15))
            }
        }
        (fpu.fpcr, fpu.fpsr) = read_fpu_modes();
        self.set_flag(ThreadFlags::FPU_RESTORE_NEEDED);
        set_fpu_enabled(false);
    }

    /// Gives the floating point unit to the process of the current thread.
    ///
    /// # Safety
    ///
    /// This must be the context of the current thread, and interrupts must be
    /// disabled until the thread returns to the process.
    #[doc(alias = "ENABLE_AND_RESTORE_FPU")]
    pub unsafe fn restore_fpu(&self) {
        self.clear_flag(ThreadFlags::FPU_RESTORE_NEEDED);
        set_fpu_enabled(true);
        cpu::synchronize_instructions();
        // SAFETY: Only this thread uses its registers.
        let fpu = unsafe { &*self.fpu.get() };
        // SAFETY: Only the process uses these registers.
        unsafe {
            asm!(
                ".arch_extension fp",
                "msr fpcr, {}", "msr fpsr, {}",
                in(reg) u64::from(fpu.fpcr), in(reg) u64::from(fpu.fpsr),
                options(nostack, preserves_flags),
            );
        }
        let base = fpu.v.as_ptr();
        if self.flags().contains(ThreadFlags::FPU_64_BIT) {
            access_fpu!("ldp", base, (0 1) (2 3) (4 5) (6 7) (8 9) (10 11) (12 13) (14 15) (16 17) (18 19) (20 21) (22 23) (24 25) (26 27) (28 29) (30 31));
        } else {
            access_fpu!("ldp", base, (0 1) (2 3) (4 5) (6 7) (8 9) (10 11) (12 13) (14 15));
        }
    }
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

const FPU_ENABLED: u64 = 3 << 20;

#[doc(alias = "IsFpuEnabled")]
fn is_fpu_enabled() -> bool {
    read_register!(cpacr_el1) & FPU_ENABLED != 0
}

fn set_fpu_enabled(is_enabled: bool) {
    let old = read_register!(cpacr_el1) & !FPU_ENABLED;
    let new = if is_enabled { old | FPU_ENABLED } else { old };
    // SAFETY: The kernel does not use the floating point unit.
    unsafe { write_register!(cpacr_el1, new) };
}

fn read_fpu_modes() -> (u32, u32) {
    let (fpcr, fpsr): (u64, u64);
    // SAFETY: Reading the registers has no effect. The unit is enabled.
    unsafe {
        asm!(
            ".arch_extension fp",
            "mrs {}, fpcr", "mrs {}, fpsr",
            out(reg) fpcr, out(reg) fpsr,
            options(nomem, nostack, preserves_flags),
        );
    }
    (fpcr as u32, fpsr as u32)
}

/// Leaves the current thread and continues with another one.
///
/// This saves the registers of the thread to `from`, which must be its own
/// context. Then it calls `next` on the stack that ends at `stack`. The result
/// is the thread that continues. If it is a new one, it starts. Otherwise this
/// function returns there.
///
/// Before `next` runs, `from` is unlocked, so another core can already continue
/// the thread. If `is_last` is set, it stays locked and never runs again.
///
/// # Safety
///
/// - Interrupts must be disabled, and `from` must belong to the current thread.
/// - Only this core may use the memory below `stack`, and only for this.
/// - `next` must return a context that it has locked, which can be `from`, or
///   which belongs to a thread that waits in this function.
#[doc(alias = "ScheduleImpl")]
pub unsafe fn switch(
    from: *const ThreadContext,
    is_last: bool,
    stack: VirtualAddress,
    next: extern "C-unwind" fn() -> *const ThreadContext,
) {
    // SAFETY: The caller promises that this is the context of the current thread.
    let current = unsafe { &*from };
    // SAFETY: As above.
    unsafe { current.save_fpu() };
    // SAFETY: As the caller promises.
    unsafe { switch_registers(from, is_last, stack.get(), next) };
}

#[unsafe(naked)]
unsafe extern "C" fn switch_registers(
    from: *const ThreadContext,
    is_last: bool,
    stack: u64,
    next: extern "C-unwind" fn() -> *const ThreadContext,
) {
    naked_asm!(
        "stp x19, x20, [x0, #0x00]",
        "stp x21, x22, [x0, #0x10]",
        "stp x23, x24, [x0, #0x20]",
        "stp x25, x26, [x0, #0x30]",
        "stp x27, x28, [x0, #0x40]",
        "stp x29, x30, [x0, #0x50]",
        "mov x4, sp",
        "str x4, [x0, #0x60]",
        "mov sp, x2",
        "tbnz w1, #0, 1f",
        "add x4, x0, #{is_locked}",
        "stlrb wzr, [x4]",
        "1:",
        "mov x29, xzr",
        "blr x3",
        "msr tpidr_el1, x0",
        "ldp x19, x20, [x0, #0x00]",
        "ldp x21, x22, [x0, #0x10]",
        "ldp x23, x24, [x0, #0x20]",
        "ldp x25, x26, [x0, #0x30]",
        "ldp x27, x28, [x0, #0x40]",
        "ldp x29, x30, [x0, #0x50]",
        "ldr x1, [x0, #0x60]",
        "mov sp, x1",
        "ret",
        is_locked = const offset_of!(ThreadContext, is_locked),
    )
}

#[doc(alias = "SupervisorModeThreadStarter")]
#[unsafe(naked)]
unsafe extern "C" fn kernel_thread_start() {
    naked_asm!("mov x0, x20", "mov x1, x21", "mov x30, xzr", "br x19",)
}

#[doc(alias = "UserModeThreadStarter")]
#[unsafe(naked)]
unsafe extern "C" fn user_thread_start() {
    naked_asm!(
        "blr x19",
        "b {return_to_user}",
        return_to_user = sym return_to_user,
    )
}

/// Continues in the process with the [`ExceptionContext`] at the stack pointer.
///
/// # Safety
///
/// Only assembly code can use this. Interrupts must be disabled, and the context
/// must describe the state of a process.
#[unsafe(naked)]
pub unsafe extern "C" fn return_to_user() {
    naked_asm!(
        "ldp x30, x20, [sp, #0xF0]",
        "ldp x21, x22, [sp, #0x100]",
        "ldr x23, [sp, #0x110]",
        "msr sp_el0, x20",
        "msr elr_el1, x21",
        "and x22, x22, #0xFFFFFFFF",
        "msr spsr_el1, x22",
        "msr tpidr_el0, x23",
        "ldp x0, x1, [sp, #0x00]",
        "ldp x2, x3, [sp, #0x10]",
        "ldp x4, x5, [sp, #0x20]",
        "ldp x6, x7, [sp, #0x30]",
        "ldp x8, x9, [sp, #0x40]",
        "ldp x10, x11, [sp, #0x50]",
        "ldp x12, x13, [sp, #0x60]",
        "ldp x14, x15, [sp, #0x70]",
        "ldp x16, x17, [sp, #0x80]",
        "ldp x18, x19, [sp, #0x90]",
        "ldp x20, x21, [sp, #0xA0]",
        "ldp x22, x23, [sp, #0xB0]",
        "ldp x24, x25, [sp, #0xC0]",
        "ldp x26, x27, [sp, #0xD0]",
        "ldp x28, x29, [sp, #0xE0]",
        "add sp, sp, #{size}",
        "eret",
        // Keeps the processor from guessing what follows.
        "dsb nsh",
        "isb",
        size = const size_of::<ExceptionContext>(),
    )
}

const _: () = assert!(size_of::<ExceptionContext>() < PAGE_SIZE);
