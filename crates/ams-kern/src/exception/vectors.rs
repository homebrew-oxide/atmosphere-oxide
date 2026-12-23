// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The code that the processor runs on an exception.
//!
//! From a process, everything goes through one path: it stores all registers at
//! the end of the kernel stack, calls [`super::handle`], and loads them again.
//!
//! From the kernel, an interrupt only stores what a function can change. Every
//! other exception uses a stack of its own, because the normal one may be the
//! reason. Two of them are part of the normal work and return: an access to
//! memory of a process that does not exist, and two entries for the same address
//! in the TLB. All others are errors in the kernel.

use core::arch::{asm, global_asm};

use ams_kern_arch::context::return_to_user;
use ams_kern_arch::cpu;
use ams_kern_arch::exception::{ExceptionContext, ThreadFlags};
use ams_kern_base::thread::{self, ThreadControl};
use ams_kern_base::{interrupt, sched};
use ams_kern_core::address::VirtualAddress;

use super::Cause;

const SYNCHRONOUS: usize = 0;
const INTERRUPT: usize = 1;
const SYSTEM_ERROR: usize = 2;

/// What the code for exceptions in the kernel stores before it knows more.
const SCRATCH_SIZE: usize = 0x20;

unsafe extern "C" {
    static ams_kern_exception_vectors: [u8; 0x800];
}

/// Makes the current core use these vectors.
///
/// Its thread must already be known, see
/// [`enter_kernel`](ams_kern_base::sched::enter_kernel).
///
/// # Safety
///
/// `stack` must be the end of a page that is always mapped and used for nothing
/// else.
pub unsafe fn install(stack: VirtualAddress) {
    let _ = thread::current();
    let stack = stack.align_down(16).get();
    // SAFETY: Nothing uses the virtual timer, so its register is free to hold the
    // stack. The caller promises that the stack is valid.
    unsafe {
        asm!("msr cntv_cval_el0, {}", in(reg) stack, options(nomem, nostack, preserves_flags));
    }
    let vectors = &raw const ams_kern_exception_vectors;
    // SAFETY: The table is complete, and what it needs is set.
    unsafe { asm!("msr vbar_el1, {}", "isb", in(reg) vectors, options(nostack, preserves_flags)) };
}

/// Handles everything that stops a process.
extern "C-unwind" fn enter_from_user(cause: usize) {
    super::handle(match cause {
        INTERRUPT => Cause::Interrupt,
        SYSTEM_ERROR => Cause::SystemError(cpu::exception_registers()),
        _ => Cause::Synchronous(cpu::exception_registers()),
    });
}

/// Handles an interrupt that has stopped the kernel.
extern "C-unwind" fn interrupt_kernel() {
    if interrupt::handle_next() {
        // Other cores have to see the maintenance until here before the thread can
        // move there.
        let flags = thread::current().context().flags();
        if flags.contains(ThreadFlags::IN_CACHE_MAINTENANCE) {
            cpu::synchronize_data();
        } else if flags.contains(ThreadFlags::IN_TLB_MAINTENANCE) {
            cpu::synchronize_data_shareable();
        }
        sched::schedule_after_interrupt();
    }
}

/// Reports an error of the kernel.
extern "C" fn fail(context: &ExceptionContext) -> ! {
    let core = cpu::current_core();
    let registers = cpu::exception_registers();
    panic!("exception in the kernel on core {core:?}: {registers:x?} {context:x?}");
}

global_asm!(
    r#"
    .macro ams_kern_vector
    .balign 0x80
    .endm

    // The exception cannot happen, because the kernel does not use the setting for it.
    .macro ams_kern_unused_vector
    ams_kern_vector
    b .
    .endm

    .macro ams_kern_user_vector cause
    ams_kern_vector
    clrex
    sub sp, sp, #{context_size}
    stp x0, x1, [sp]
    mov x0, #\cause
    b ams_kern_from_user
    .endm

    .macro ams_kern_return
    eret
    // Keeps the processor from guessing what follows.
    dsb nsh
    isb
    .endm

    .pushsection .text.ams_kern_vectors, "ax", %progbits
    .hidden ams_kern_exception_vectors
    .global ams_kern_exception_vectors
    .balign 0x800
ams_kern_exception_vectors:
    // From the kernel with the stack of the process.
    ams_kern_unused_vector
    ams_kern_unused_vector
    ams_kern_unused_vector
    ams_kern_unused_vector
    // From the kernel.
    ams_kern_vector
    b ams_kern_synchronous_from_kernel
    ams_kern_vector
    b ams_kern_interrupt_from_kernel
    ams_kern_unused_vector
    ams_kern_vector
    b ams_kern_error_from_kernel
    // From a process in the AArch64 state and then in the AArch32 state.
    .rept 2
    ams_kern_user_vector {synchronous}
    ams_kern_user_vector {interrupt}
    ams_kern_unused_vector
    ams_kern_user_vector {system_error}
    .endr
    .balign 0x80

ams_kern_from_user:
    stp x2, x3, [sp, #0x10]
    stp x4, x5, [sp, #0x20]
    stp x6, x7, [sp, #0x30]
    stp x8, x9, [sp, #0x40]
    stp x10, x11, [sp, #0x50]
    stp x12, x13, [sp, #0x60]
    stp x14, x15, [sp, #0x70]
    stp x16, x17, [sp, #0x80]
    stp x18, x19, [sp, #0x90]
    stp x20, x21, [sp, #0xA0]
    stp x22, x23, [sp, #0xB0]
    stp x24, x25, [sp, #0xC0]
    stp x26, x27, [sp, #0xD0]
    stp x28, x29, [sp, #0xE0]
    mrs x20, sp_el0
    stp x30, x20, [sp, #0xF0]
    mrs x21, elr_el1
    mrs x22, spsr_el1
    // The upper half is the field that tells whether a call is complete.
    mov w22, w22
    stp x21, x22, [sp, #0x100]
    mrs x23, tpidr_el0
    stp x23, xzr, [sp, #0x110]
    // The calls in the kernel end here for a debugger.
    mov x29, xzr
    bl {enter_from_user}
    b {return_to_user}

ams_kern_interrupt_from_kernel:
    sub sp, sp, #0xB0
    stp x0, x1, [sp, #0x00]
    stp x2, x3, [sp, #0x10]
    stp x4, x5, [sp, #0x20]
    stp x6, x7, [sp, #0x30]
    stp x8, x9, [sp, #0x40]
    stp x10, x11, [sp, #0x50]
    stp x12, x13, [sp, #0x60]
    stp x14, x15, [sp, #0x70]
    stp x16, x17, [sp, #0x80]
    stp x18, x30, [sp, #0x90]
    mrs x0, elr_el1
    mrs x1, spsr_el1
    stp x0, x1, [sp, #0xA0]
    bl {interrupt_kernel}
    ldp x0, x1, [sp, #0xA0]
    msr elr_el1, x0
    msr spsr_el1, x1
    ldp x0, x1, [sp, #0x00]
    ldp x2, x3, [sp, #0x10]
    ldp x4, x5, [sp, #0x20]
    ldp x6, x7, [sp, #0x30]
    ldp x8, x9, [sp, #0x40]
    ldp x10, x11, [sp, #0x50]
    ldp x12, x13, [sp, #0x60]
    ldp x14, x15, [sp, #0x70]
    ldp x16, x17, [sp, #0x80]
    ldp x18, x30, [sp, #0x90]
    add sp, sp, #0xB0
    ams_kern_return

    // Stores x0 to x2 at the end of the stack for exceptions, and lets x0 point
    // there. The only register that is free for the first step belongs to the
    // process, so it gets the address of the thread local region back.
    .macro ams_kern_free_registers
    msr tpidrro_el0, x0
    mrs x0, cntv_cval_el0
    // The register has 56 bits.
    sbfx x0, x0, #0, #56
    sub x0, x0, #{scratch_size}
    stp x1, x2, [x0]
    mrs x1, tpidrro_el0
    str x1, [x0, #0x10]
    mrs x1, tpidr_el1
    ldr x1, [x1, #{region_offset}]
    msr tpidrro_el0, x1
    .endm

ams_kern_synchronous_from_kernel:
    ams_kern_free_registers
    mrs x1, esr_el1
    lsr x2, x1, #26
    and x1, x1, #0x3F
    cmp x2, #0x21
    b.eq 1f
    cmp x2, #0x25
    b.ne ams_kern_fail
1:
    cmp x1, #0x30
    b.eq 2f
    cmp x2, #0x25
    b.ne ams_kern_fail
    mrs x1, elr_el1
    adrp x2, ams_kern_user_access_start
    add x2, x2, :lo12:ams_kern_user_access_start
    cmp x1, x2
    b.lo ams_kern_fail
    adrp x2, ams_kern_user_access_end
    add x2, x2, :lo12:ams_kern_user_access_end
    cmp x1, x2
    b.hs ams_kern_fail
    // The function returns zero to its caller.
    msr elr_el1, x30
    ldp x1, x2, [x0]
    mov x0, xzr
    ams_kern_return
2:
    mrs x1, far_el1
    lsr x1, x1, #12
    tlbi vaae1, x1
    dsb ish
    isb
    ldp x1, x2, [x0]
    ldr x0, [x0, #0x10]
    ams_kern_return

ams_kern_error_from_kernel:
    ams_kern_free_registers
ams_kern_fail:
    sub x0, x0, #{context_size}
    stp x3, x4, [x0, #0x18]
    stp x5, x6, [x0, #0x28]
    stp x7, x8, [x0, #0x38]
    stp x9, x10, [x0, #0x48]
    stp x11, x12, [x0, #0x58]
    stp x13, x14, [x0, #0x68]
    stp x15, x16, [x0, #0x78]
    stp x17, x18, [x0, #0x88]
    stp x19, x20, [x0, #0x98]
    stp x21, x22, [x0, #0xA8]
    stp x23, x24, [x0, #0xB8]
    stp x25, x26, [x0, #0xC8]
    stp x27, x28, [x0, #0xD8]
    stp x29, x30, [x0, #0xE8]
    ldp x1, x2, [x0, #{context_size}]
    ldr x3, [x0, #({context_size} + 0x10)]
    stp x3, x1, [x0]
    str x2, [x0, #0x10]
    mov x1, sp
    mrs x2, elr_el1
    stp x1, x2, [x0, #0xF8]
    mrs x1, spsr_el1
    mov w1, w1
    mrs x2, tpidr_el0
    stp x1, x2, [x0, #0x108]
    str xzr, [x0, #0x118]
    mov sp, x0
    b {fail}
    .popsection
    "#,
    synchronous = const SYNCHRONOUS,
    interrupt = const INTERRUPT,
    system_error = const SYSTEM_ERROR,
    context_size = const size_of::<ExceptionContext>(),
    scratch_size = const SCRATCH_SIZE,
    region_offset = const ThreadControl::USER_REGION_ADDRESS_OFFSET,
    enter_from_user = sym enter_from_user,
    return_to_user = sym return_to_user,
    interrupt_kernel = sym interrupt_kernel,
    fail = sym fail,
);
