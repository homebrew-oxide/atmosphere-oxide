// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The ways into the monitor and out of it again.
//!
//! Rust code gets a stack from the code here. The cores 0 to 2 share one for
//! calls and interrupts, because the TZRAM has no room for more.

use core::arch::{global_asm, naked_asm};
use core::sync::atomic::AtomicU32;

use ams_exo_arch::cache;
use ams_exo_boot::layout::{
    VIRTUAL_DEVICE_GIC_CPU_INTERFACE, VIRTUAL_TZRAM_BOOT_CODE, VIRTUAL_TZRAM_PROGRAM,
};
use ams_exo_boot::stack;
use exosphere_program::cpu::system_registers::SPSR_EL3;
use exosphere_program::{BOOT_ENTRY, WAKE_ENTRY, WARM_START_LOCK_OFFSET};

/// Protects the common stack of the cores 0 to 2.
#[doc(alias = "CommonSmcStackLock")]
static COMMON_STACK_LOCK: AtomicU32 = AtomicU32::new(0);

/// Set by the first core that takes an exception it should not.
static HAS_FAILED: AtomicU32 = AtomicU32::new(0);

const HALF_BOOT_CODE: u64 = VIRTUAL_TZRAM_BOOT_CODE.size() / 2;

// An exception of a lower level enters with its registers in use, and with the
// stack for exceptions of this core. That one is only big enough for the
// registers that the code needs to get a better stack.
global_asm!(
    ".macro vector handler",
    ".balign 0x80",
    "b \\handler",
    ".endm",
    //
    ".section .vectors, \"ax\"",
    ".balign 0x800",
    // From this level.
    ".rept 8",
    "vector unexpected_exception",
    ".endr",
    // From a lower level in AArch64 state.
    ".balign 0x80",
    "stp x29, x30, [sp, #-0x10]!",
    "mrs x30, esr_el3",
    "lsr w30, w30, #26",
    "cmp w30, #0x17",
    "b.eq enter_call",
    "b unexpected_exception",
    "vector unexpected_exception",
    "vector enter_interrupt",
    "vector unexpected_exception",
    // From a lower level in AArch32 state.
    "vector unexpected_exception",
    "vector unexpected_exception",
    "vector enter_interrupt",
    "vector unexpected_exception",
    ".balign 0x80",
    //
    ".section .text.entry, \"ax\"",
    // Changes to the stack for calls and saves all other registers that a Rust
    // function can change. After this, x0 to x7 are an array on the stack.
    ".macro enter",
    "mrs x29, mpidr_el1",
    "and x29, x29, #3",
    "cmp x29, #3",
    "b.eq 3f",
    "stp x0, x1, [sp, #-0x10]!",
    "adrp x29, {common_stack_lock}",
    "add x29, x29, :lo12:{common_stack_lock}",
    "mov w0, #1",
    "sevl",
    "1: wfe",
    "2: ldaxr w1, [x29]",
    "cbnz w1, 1b",
    "stxr w1, w0, [x29]",
    "cbnz w1, 2b",
    "ldp x0, x1, [sp], #0x10",
    "mov x30, sp",
    "ldr x29, ={common_stack}",
    "mov sp, x29",
    "stp x29, x30, [sp, #-0x10]!",
    "3: stp x18, x19, [sp, #-0x10]!",
    "stp x16, x17, [sp, #-0x10]!",
    "stp x14, x15, [sp, #-0x10]!",
    "stp x12, x13, [sp, #-0x10]!",
    "stp x10, x11, [sp, #-0x10]!",
    "stp x8, x9, [sp, #-0x10]!",
    "stp x6, x7, [sp, #-0x10]!",
    "stp x4, x5, [sp, #-0x10]!",
    "stp x2, x3, [sp, #-0x10]!",
    "stp x0, x1, [sp, #-0x10]!",
    ".endm",
    //
    "enter_call:",
    "enter",
    "mrs x0, esr_el3",
    "and x0, x0, #0xFFFF",
    "mov x1, sp",
    "bl {handle_call}",
    "b return_from_exception",
    //
    "enter_interrupt:",
    "stp x29, x30, [sp, #-0x10]!",
    "enter",
    "bl {handle_interrupt}",
    //
    "return_from_exception:",
    "ldp x0, x1, [sp], #0x10",
    "ldp x2, x3, [sp], #0x10",
    "ldp x4, x5, [sp], #0x10",
    "ldp x6, x7, [sp], #0x10",
    "ldp x8, x9, [sp], #0x10",
    "ldp x10, x11, [sp], #0x10",
    "ldp x12, x13, [sp], #0x10",
    "ldp x14, x15, [sp], #0x10",
    "ldp x16, x17, [sp], #0x10",
    "ldp x18, x19, [sp], #0x10",
    "mrs x29, mpidr_el1",
    "and x29, x29, #3",
    "cmp x29, #3",
    "b.eq 1f",
    "ldp x29, x30, [sp], #0x10",
    "mov sp, x30",
    "adrp x29, {common_stack_lock}",
    "add x29, x29, :lo12:{common_stack_lock}",
    "stlr wzr, [x29]",
    "1: ldp x29, x30, [sp], #0x10",
    "eret",
    // The stack of this core can be the reason for the exception. The one of
    // core 3 is the largest, and the console restarts anyway.
    "unexpected_exception:",
    "adrp x0, {has_failed}",
    "add x0, x0, :lo12:{has_failed}",
    "mov w1, #1",
    "1: ldaxr w2, [x0]",
    "stxr w3, w1, [x0]",
    "cbnz w3, 1b",
    "cbnz w2, 2f",
    "ldr x0, ={core3_stack}",
    "mov sp, x0",
    "b {report_exception}",
    "2: wfi",
    "b 2b",
    //
    // The linker script checks that the code is where the start programs jump to.
    ".global __boot_entry, __wake_entry",
    ".set __boot_entry, {boot_entry}",
    ".set __wake_entry, {wake_entry}",
    //
    ".section .text.wake_entry, \"ax\"",
    "ldr x20, ={wake_stack}",
    "mov sp, x20",
    "b {wake}",
    ".ltorg",
    //
    ".macro clear start, size",
    "ldr x0, =\\start",
    "ldr x1, =\\size",
    "9: stp xzr, xzr, [x0], #0x10",
    "subs x1, x1, #0x10",
    "b.hi 9b",
    ".endm",
    //
    ".section .boot.entry, \"ax\"",
    ".global _start",
    "_start:",
    "msr spsel, #1",
    "ldr x20, ={boot_entry}",
    "mov sp, x20",
    "clear __bss_start, __bss_size",
    "bl {boot}",
    "b leave_boot",
    ".ltorg",
    // The boot code and its stack share the memory with the stacks for later.
    ".section .text.entry",
    "leave_boot:",
    "clear {boot_code_high}, {half_boot_code}",
    "ldr x20, ={core3_stack}",
    "mov sp, x20",
    "clear {boot_code_low}, {half_boot_code}",
    "b {finish_boot}",
    ".ltorg",
    common_stack_lock = sym COMMON_STACK_LOCK,
    common_stack = const stack::CORE012_SMC,
    handle_call = sym super::handle_call,
    handle_interrupt = sym super::handle_interrupt,
    has_failed = sym HAS_FAILED,
    core3_stack = const stack::CORE3_SMC,
    report_exception = sym super::report_exception,
    wake_stack = const stack::WARMBOOT,
    wake = sym super::wake,
    boot_entry = const BOOT_ENTRY,
    wake_entry = const WAKE_ENTRY,
    boot = sym super::boot::boot,
    boot_code_high = const VIRTUAL_TZRAM_BOOT_CODE.start() + HALF_BOOT_CODE,
    boot_code_low = const VIRTUAL_TZRAM_BOOT_CODE.start(),
    half_boot_code = const HALF_BOOT_CODE,
    finish_boot = sym super::finish_boot,
);

/// Starts the lower level. `stack` is where the next exception of this core
/// saves its registers.
///
/// This also lets the next core use the stack of the warm start.
///
/// # Safety
///
/// The core must not have a lock, and `stack` must be only for this core.
#[doc(alias = "JumpToLowerExceptionLevel")]
#[doc(alias = "ReleaseCommonWarmbootStack")]
#[unsafe(naked)]
pub unsafe extern "C" fn enter_lower_level(argument: u64, address: u64, stack: u64) -> ! {
    naked_asm!(
        "msr elr_el3, x1",
        "mov sp, x2",
        "ldr x1, ={spsr}",
        "msr spsr_el3, x1",
        // Each core has its byte in a line of its own, so the write from the
        // cache cannot undo what a core without a cache does at the same time.
        "ldr x1, ={lock}",
        "mrs x2, mpidr_el1",
        "and x2, x2, #3",
        "add x1, x1, x2, lsl #6",
        "strb wzr, [x1]",
        "dc civac, x1",
        "dsb sy",
        "sev",
        "isb",
        "eret",
        ".ltorg",
        spsr = const SPSR_EL3,
        lock = const VIRTUAL_TZRAM_PROGRAM.start() + 0x800 + WARM_START_LOCK_OFFSET,
    )
}

/// Turns this core off. The flow controller must be ready for it.
///
/// The common stack is free after this, so the caller must not have anything on
/// it that somebody still needs.
///
/// # Safety
///
/// The caller must run on the stack for calls, and must not have a lock.
#[doc(alias = "PivotStackAndInvoke")]
#[unsafe(naked)]
pub unsafe extern "C" fn power_off() -> ! {
    naked_asm!(
        "bl {release_common_stack}",
        // Neither this nor the rest uses a stack.
        "bl {flush_data}",
        "b {wait_for_power_off}",
        release_common_stack = sym release_common_stack,
        flush_data = sym cache::flush_data,
        wait_for_power_off = sym wait_for_power_off,
    )
}

/// Continues with `function` on the empty common stack.
///
/// # Safety
///
/// No other core may run, and nobody may need what is on the common stack or on
/// the one of this core.
#[doc(alias = "PivotStackAndInvoke")]
#[unsafe(naked)]
pub unsafe extern "C" fn restart_on_common_stack(function: extern "C" fn() -> !) -> ! {
    naked_asm!(
        "ldr x1, ={common_stack}",
        "mov sp, x1",
        "br x0",
        ".ltorg",
        common_stack = const stack::CORE012_SMC,
    )
}

/// Lets the other cores use the common stack, if this core has it. This changes
/// only `x0`.
///
/// # Safety
///
/// Nobody may use the stack after this: either the core does not need one any
/// more, or no other core runs.
#[doc(alias = "ReleaseCommonSmcStackLock")]
#[unsafe(naked)]
pub unsafe extern "C" fn release_common_stack() {
    naked_asm!(
        "mrs x0, mpidr_el1",
        "and x0, x0, #3",
        "cmp x0, #3",
        "b.eq 1f",
        "adrp x0, {lock}",
        "add x0, x0, :lo12:{lock}",
        "stlr wzr, [x0]",
        "1: ret",
        lock = sym COMMON_STACK_LOCK,
    )
}

/// Takes this core out of the cluster and waits until its power is off.
///
/// # Safety
///
/// The flow controller must be ready to turn the core off. Nothing that this
/// core has in its stack may be necessary after that.
#[doc(alias = "FinalizePowerOff")]
#[unsafe(naked)]
pub unsafe extern "C" fn wait_for_power_off() -> ! {
    naked_asm!(
        // From here on, nothing new gets into the caches.
        "mrs x0, sctlr_el1",
        "and x0, x0, #~(1 << 2)",
        "msr sctlr_el1, x0",
        "isb",
        "mrs x0, sctlr_el3",
        "and x0, x0, #~(1 << 2)",
        "msr sctlr_el3, x0",
        "isb",
        // Stop the prefetching of page tables, instructions and data.
        "mrs x0, s3_1_c15_c2_1",
        "orr x0, x0, #(1 << 38)",
        "and x0, x0, #~(3 << 35)",
        "and x0, x0, #~(3 << 32)",
        "msr s3_1_c15_c2_1, x0",
        "isb",
        "dsb sy",
        "bl {flush_local_data}",
        // Leave the coherency with the other cores.
        "mrs x0, s3_1_c15_c2_1",
        "and x0, x0, #~(1 << 6)",
        "msr s3_1_c15_c2_1, x0",
        // The core gets no interrupts, not even around the controller.
        "ldr x1, ={interrupt_control}",
        "mov w0, #0x1E0",
        "str w0, [x1]",
        "mrs x0, osdlr_el1",
        "orr x0, x0, #1",
        "msr osdlr_el1, x0",
        "isb",
        "dsb sy",
        "1: wfi",
        "b 1b",
        ".ltorg",
        flush_local_data = sym cache::flush_local_data,
        interrupt_control = const VIRTUAL_DEVICE_GIC_CPU_INTERFACE.start(),
    )
}
