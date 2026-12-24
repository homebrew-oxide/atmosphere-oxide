// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The functions that the compiler calls to copy and to fill memory.
//!
//! The ones that come with it only use one register at a time here, since the
//! kernel cannot use those for floating-point numbers. That is slow for the
//! registers of a process and other small structures, which every call copies.
//!
//! The end of the memory is one block, which can overlap with the ones before. So the
//! accesses are not always aligned, and the memory management unit must be on. The
//! loader cannot use these functions.

use core::arch::naked_asm;
use core::ffi::c_void;

#[unsafe(no_mangle)]
#[unsafe(naked)]
unsafe extern "C" fn memcpy(to: *mut c_void, from: *const c_void, size: usize) -> *mut c_void {
    naked_asm!(
        "add x4, x1, x2",
        "add x5, x0, x2",
        "cmp x2, #16",
        "b.lo 4f",
        "cmp x2, #32",
        "b.ls 3f",
        "mov x3, x0",
        "subs x2, x2, #64",
        "b.ls 2f",
        "1:",
        "ldp x6, x7, [x1], #64",
        "ldp x8, x9, [x1, #-48]",
        "ldp x10, x11, [x1, #-32]",
        "ldp x12, x13, [x1, #-16]",
        "stp x6, x7, [x3], #64",
        "stp x8, x9, [x3, #-48]",
        "stp x10, x11, [x3, #-32]",
        "stp x12, x13, [x3, #-16]",
        "subs x2, x2, #64",
        "b.hi 1b",
        "sub x1, x4, #64",
        "sub x3, x5, #64",
        "2:",
        "ldp x6, x7, [x1]",
        "ldp x8, x9, [x1, #16]",
        "ldp x10, x11, [x4, #-32]",
        "ldp x12, x13, [x4, #-16]",
        "stp x6, x7, [x3]",
        "stp x8, x9, [x3, #16]",
        "stp x10, x11, [x5, #-32]",
        "stp x12, x13, [x5, #-16]",
        "ret",
        "3:",
        "ldp x6, x7, [x1]",
        "ldp x8, x9, [x4, #-16]",
        "stp x6, x7, [x0]",
        "stp x8, x9, [x5, #-16]",
        "ret",
        "4:",
        "tbz x2, #3, 5f",
        "ldr x6, [x1]",
        "ldur x7, [x4, #-8]",
        "str x6, [x0]",
        "stur x7, [x5, #-8]",
        "ret",
        "5:",
        "cbz x2, 7f",
        "mov x3, x0",
        "6:",
        "ldrb w6, [x1], #1",
        "strb w6, [x3], #1",
        "cmp x1, x4",
        "b.ne 6b",
        "7:",
        "ret",
    )
}

#[unsafe(no_mangle)]
#[unsafe(naked)]
unsafe extern "C" fn memset(to: *mut c_void, value: i32, size: usize) -> *mut c_void {
    naked_asm!(
        "bfi w1, w1, #8, #8",
        "bfi w1, w1, #16, #16",
        "bfi x1, x1, #32, #32",
        "add x4, x0, x2",
        "cmp x2, #16",
        "b.lo 4f",
        "stp x1, x1, [x0]",
        "stp x1, x1, [x4, #-16]",
        "cmp x2, #32",
        "b.ls 3f",
        "stp x1, x1, [x4, #-32]",
        "mov x3, x0",
        "subs x2, x2, #48",
        "b.ls 3f",
        "2:",
        "stp x1, x1, [x3, #16]",
        "stp x1, x1, [x3, #32]!",
        "subs x2, x2, #32",
        "b.hi 2b",
        "3:",
        "ret",
        "4:",
        "mov x3, x0",
        "5:",
        "cmp x3, x4",
        "b.eq 3b",
        "strb w1, [x3], #1",
        "b 5b",
    )
}
