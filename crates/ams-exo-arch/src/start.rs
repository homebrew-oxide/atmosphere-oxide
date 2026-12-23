// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The first instructions after a reset.

use core::arch::naked_asm;

/// Works around an erratum of the processor: the branch predictor can have
/// wrong entries after a reset. If a debugger has kept the OS lock, the core
/// resets once more.
///
/// Entry code calls it before it has a stack. It changes only `x0`.
///
/// # Safety
///
/// The core must have just come out of a reset, because it can go through
/// another one.
#[doc(alias = "ERRATUM_INVALIDATE_BTB_AT_BOOT")]
#[unsafe(naked)]
pub unsafe extern "C" fn prepare_core() {
    naked_asm!(
        // `ic` also clears the branch predictor while this bit is set.
        "mrs x0, s3_1_c15_c2_0",
        "orr x0, x0, #1",
        "msr s3_1_c15_c2_0, x0",
        "dsb sy",
        "isb",
        "ic iallu",
        "dsb sy",
        "isb",
        "mrs x0, s3_1_c15_c2_0",
        "bic x0, x0, #1",
        "msr s3_1_c15_c2_0, x0",
        // The write needs some time.
        ".rept 7",
        "nop",
        ".endr",
        "mrs x0, oslsr_el1",
        "tbz x0, #1, 2f",
        "msr oslar_el1, xzr",
        "mov x0, #(1 << 63)",
        "msr s3_1_c15_c2_0, x0",
        "isb",
        "mov x0, #3",
        "msr rmr_el3, x0",
        "isb",
        "dsb sy",
        "1: wfi",
        "b 1b",
        // Keeps the core from guessing its way past the reset.
        ".rept 65",
        "nop",
        ".endr",
        "2: mov x0, #1",
        "msr oslar_el1, x0",
        "ret",
    )
}
