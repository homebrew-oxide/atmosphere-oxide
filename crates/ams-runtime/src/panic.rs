// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::arch::asm;
use core::panic::PanicInfo;
use core::sync::atomic::Ordering::SeqCst;

use ams_common::FatalErrorContext;
use ams_os::{Mutex, abort_result};
use ams_results::Error;
use ams_svc_user::{synchronize_preemption_state, with_thread_local_region};

/// Crashes in the way that the crash handler recognizes. The value ends up in `x0` of the report.
#[doc(alias("AbortImpl", "AbortWithValue"))]
fn abort_with_value(value: u64) -> ! {
    // SAFETY: nothing is mapped at the address, so this only raises an exception.
    unsafe {
        asm!(
            "2:",
            "str x28, [x27]",
            "b 2b",
            in("x0") value,
            in("x27") FatalErrorContext::STD_ABORT_MAGIC_ADDRESS,
            in("x28") FatalErrorContext::STD_ABORT_MAGIC_VALUE,
            options(noreturn, nostack),
        )
    }
}

/// Lets the scheduler preempt the thread again, in case it held a busy lock.
#[doc(alias = "PrepareAbort")]
fn allow_preemption() {
    let was_interrupted = with_thread_local_region(|region| {
        region.disable_count.store(0, SeqCst);
        region.interrupt_flag.load(SeqCst) != 0
    });
    if was_interrupted {
        synchronize_preemption_state();
    }
}

#[doc(alias = "VAbortImpl")]
#[panic_handler]
fn panic(_info: &PanicInfo<'_>) -> ! {
    static ABORTING: Mutex<()> = Mutex::new(());

    allow_preemption();
    let value = abort_result().map_or(0, Error::raw).into();
    if ABORTING.is_locked_by_current_thread() {
        abort_with_value(value);
    }
    let _guard = ABORTING.lock();
    abort_with_value(value)
}
