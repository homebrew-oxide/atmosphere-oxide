// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The core that runs the program.

use core::arch::asm;

use crate::read_register;

#[doc(alias = "GetCurrentCoreId")]
pub fn current() -> usize {
    read_register!(mpidr_el1) as usize & 3
}

/// Returns true if a debugger can stop the normal world.
#[doc(alias = "IsJtagEnabled")]
pub fn is_jtag_enabled() -> bool {
    read_register!(dbgauthstatus_el1) & 3 == 3
}

/// Waits until all memory accesses are done.
#[doc(alias = "DataSynchronizationBarrier")]
pub fn synchronize_data() {
    // SAFETY: A barrier only waits.
    unsafe { asm!("dsb sy", options(nostack, preserves_flags)) };
}

/// Waits until all cores see the memory accesses of this one.
#[doc(alias = "DataSynchronizationBarrierInnerShareable")]
pub fn synchronize_shared_data() {
    // SAFETY: A barrier only waits.
    unsafe { asm!("dsb ish", options(nostack, preserves_flags)) };
}

/// Makes changes of system registers count for the next instruction.
#[doc(alias = "InstructionSynchronizationBarrier")]
pub fn synchronize_instructions() {
    // SAFETY: A barrier only waits.
    unsafe { asm!("isb", options(nostack, preserves_flags)) };
}

/// Stops the core for good.
#[doc(alias = "AMS_INFINITE_LOOP")]
pub fn halt() -> ! {
    loop {
        // SAFETY: The core sleeps until the next interrupt.
        unsafe { asm!("wfi", options(nomem, nostack, preserves_flags)) };
    }
}
