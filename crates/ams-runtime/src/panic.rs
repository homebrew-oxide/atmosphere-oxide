// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::arch::asm;
use core::panic::PanicInfo;
use core::sync::atomic::Ordering::SeqCst;

use ams_common::FatalErrorContext;
use ams_diag::log;
use ams_os::{Mutex, abort_result, current_process_id, thread};
use ams_results::Error;
use ams_svc_user::{
    Handle, current_thread_handle, synchronize_preemption_state, with_thread_local_region,
};

use crate::{crash::return_addresses, memory::OwnMemory};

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

#[doc(alias("DefaultAbortObserver", "TentativeDumpStackTrace"))]
fn print(info: &PanicInfo<'_>) {
    let thread = thread::current();
    log!(
        "Abort: process={:#04x}, thread={} ({})",
        current_process_id(),
        thread.id(),
        thread.name(),
    );
    if let Some(location) = info.location() {
        log!("{location}");
    }
    log!("{}", info.message());

    let frame: u64;
    // SAFETY: this only reads a register.
    unsafe { asm!("mov {}, x29", out(reg) frame, options(nomem, nostack, preserves_flags)) };
    log!("----------------Stack Trace----------------");
    for address in return_addresses(&OwnMemory, frame).take(FatalErrorContext::MAX_STACK_TRACE) {
        log!("{address:#018x}");
    }
    log!("-------------------------------------------");
}

#[doc(alias = "VAbortImpl")]
#[panic_handler]
fn panic(info: &PanicInfo<'_>) -> ! {
    static ABORTING: Mutex<()> = Mutex::new(());

    allow_preemption();
    let value = abort_result().map_or(0, Error::raw).into();
    // Without a handle the thread cannot use locks, for example before the main thread has its own.
    let has_handle = current_thread_handle() != Handle::INVALID;
    if !has_handle || ABORTING.is_locked_by_current_thread() {
        abort_with_value(value);
    }
    let _guard = ABORTING.lock();
    if ams_diag::ENABLED {
        print(info);
    }
    abort_with_value(value)
}
