// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::arch::asm;
use core::panic::PanicInfo;
use core::sync::atomic::Ordering::SeqCst;

use ams_common::FatalErrorContext;
use ams_diag::{AbortInfo, log};
use ams_os::{Mutex, abort_result, current_process_id, thread};
use ams_results::Error;
use ams_svc_user::{
    Handle, current_thread_handle, synchronize_preemption_state, with_thread_local_region,
};

use crate::backtrace::{backtrace, start_after_panic};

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
pub fn allow_preemption() {
    let was_interrupted = with_thread_local_region(|region| {
        region.disable_count.store(0, SeqCst);
        region.interrupt_flag.load(SeqCst) != 0
    });
    if was_interrupted {
        synchronize_preemption_state();
    }
}

#[doc(alias = "DefaultAbortObserver")]
fn print(info: &AbortInfo<'_>) {
    let thread = thread::current();
    log!(
        "Abort: process={:#04x}, thread={} ({})",
        current_process_id(),
        thread.id(),
        thread.name(),
    );
    if let Some(location) = info.location {
        log!("{location}");
    }
    log!("{}", info.message);

    log!("----------------Stack Trace----------------");
    for address in backtrace(&mut [0; FatalErrorContext::MAX_STACK_TRACE]) {
        log!("{address:#018x}");
    }
    log!("-------------------------------------------");
}

#[doc(alias = "VAbortImpl")]
#[panic_handler]
fn panic(info: &PanicInfo<'_>) -> ! {
    static ABORTING: Mutex<()> = Mutex::new(());

    allow_preemption();
    let result = abort_result();
    let value = result.map_or(0, Error::raw).into();
    // Without a handle the thread cannot use locks, for example before the main thread has its own.
    let has_handle = current_thread_handle() != Handle::INVALID;
    if !has_handle || ABORTING.is_locked_by_current_thread() {
        abort_with_value(value);
    }
    let _guard = ABORTING.lock();
    start_after_panic();
    let info = AbortInfo {
        message: format_args!("{}", info.message()),
        location: info.location(),
        result,
    };
    ams_diag::notify_abort(&info, print);
    abort_with_value(value)
}
