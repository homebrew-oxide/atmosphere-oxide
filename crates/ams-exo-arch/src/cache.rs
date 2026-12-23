// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Maintenance of whole caches.
//!
//! The functions that go through a data cache do not use the stack, so code
//! that has just turned the caches off can call them. They change only `x0` to
//! `x11`.

use core::arch::{asm, naked_asm};

use crate::core::{synchronize_instructions, synchronize_shared_data};
use crate::read_register;

/// Applies an instruction to all lines of the caches from level 1 up to the
/// one that a field of `clidr_el1` names.
macro_rules! for_each_line {
    ($instruction:literal, $last_level:literal) => {
        naked_asm!(
            "mrs x0, clidr_el1",
            concat!("ubfx x1, x0, #", $last_level, ", #3"),
            "mov x2, #0",
            "1: cmp x2, x1",
            "b.hs 5f",
            // The type of the cache at this level. Below 2, it has no data.
            "add x3, x2, x2, lsl #1",
            "lsr x3, x0, x3",
            "and x3, x3, #7",
            "cmp x3, #2",
            "b.lo 4f",
            "lsl x3, x2, #1",
            "msr csselr_el1, x3",
            "isb",
            "mrs x4, ccsidr_el1",
            "and x5, x4, #7",
            "add x5, x5, #4",
            "ubfx x6, x4, #3, #10",
            "clz w7, w6",
            "ubfx x4, x4, #13, #15",
            // `x6` counts the ways and `x8` the sets, both down to 0.
            "2: mov x8, x4",
            "3: lsl x9, x6, x7",
            "lsl x10, x8, x5",
            "orr x9, x9, x10",
            "orr x9, x9, x3",
            concat!("dc ", $instruction, ", x9"),
            "subs x8, x8, #1",
            "b.hs 3b",
            "subs x6, x6, #1",
            "b.hs 2b",
            "4: add x2, x2, #1",
            "b 1b",
            "5: dsb sy",
            "ret",
        )
    };
}

/// Writes all data back to memory and drops it from the caches.
#[doc(alias = "FlushEntireDataCache")]
#[unsafe(naked)]
pub extern "C" fn flush_data() {
    for_each_line!("cisw", 24)
}

/// Writes all data of the caches that belong to this core back to the caches
/// that it shares with others.
#[doc(alias = "FlushEntireDataCacheLocal")]
#[unsafe(naked)]
pub extern "C" fn flush_local_data() {
    for_each_line!("cisw", 21)
}

/// Drops all data from the caches.
///
/// # Safety
///
/// The caches must have no data that the program needs. That is so if they were
/// off since the reset.
#[doc(alias = "InvalidateEntireDataCache")]
#[unsafe(naked)]
pub unsafe extern "C" fn invalidate_data() {
    for_each_line!("isw", 24)
}

/// Writes a range back to memory and drops it from the caches. This also works
/// for memory that the normal world can change at the same time.
///
/// The core takes an exception if a part of the range is not mapped.
#[doc(alias = "FlushDataCache")]
pub fn flush_range(start: usize, size: usize) {
    let line_size = 4 << (read_register!(ctr_el0) >> 16 & 0xF);
    let end = start + size;
    for line in (start & !(line_size - 1)..end).step_by(line_size) {
        // SAFETY: The program reads the same data from memory after this.
        unsafe { asm!("dc civac, {}", in(reg) line, options(nostack, preserves_flags)) };
    }
    synchronize_shared_data();
}

/// Makes the core read instructions from memory again.
#[doc(alias = "EnsureInstructionConsistency")]
pub fn invalidate_instructions() {
    synchronize_shared_data();
    // SAFETY: The core reads the same instructions again from memory.
    unsafe { asm!("ic iallu", options(nostack, preserves_flags)) };
    synchronize_shared_data();
    synchronize_instructions();
}
