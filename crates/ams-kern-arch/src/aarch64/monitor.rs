// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Calls to the secure monitor.

use core::arch::asm;

/// Calls the secure monitor. `ID` tells it whether the kernel or a process asks.
///
/// # Safety
///
/// The function must not change memory that belongs to something else, and
/// interrupts must be disabled.
#[doc(alias = "SecureMonitorCall")]
pub unsafe fn call<const ID: u16>(registers: &mut [u64; 8]) {
    let [x0, x1, x2, x3, x4, x5, x6, x7] = registers;
    // SAFETY: The caller promises that the function is fine to call. The monitor
    // changes no other registers than these.
    unsafe {
        asm!(
            "smc #{id}",
            id = const ID,
            inout("x0") *x0,
            inout("x1") *x1,
            inout("x2") *x2,
            inout("x3") *x3,
            inout("x4") *x4,
            inout("x5") *x5,
            inout("x6") *x6,
            inout("x7") *x7,
            out("x8") _, out("x9") _, out("x10") _, out("x11") _, out("x12") _,
            out("x13") _, out("x14") _, out("x15") _, out("x16") _, out("x17") _,
            out("x18") _,
            options(nostack),
        );
    }
}
