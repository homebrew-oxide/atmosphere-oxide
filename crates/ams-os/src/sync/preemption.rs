// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the locks need that never enter the kernel.

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering::*};

use ams_svc::{Handle, InfoType};
use ams_svc_user::{info, synchronize_preemption_state, with_thread_local_region};

use crate::expect_success;

/// Panics if the process may not keep the scheduler from preempting it.
#[doc(alias = "CallCheckBusyMutexPermission")]
fn check_permission() {
    const SYNCHRONIZE_PREEMPTION_STATE: u64 = 0x36;
    static IS_PERMITTED: AtomicBool = AtomicBool::new(false);

    if !IS_PERMITTED.load(Relaxed) {
        let kind = InfoType::IS_SVC_PERMITTED;
        let value = info(kind, Handle::INVALID, SYNCHRONIZE_PREEMPTION_STATE);
        assert!(expect_success(value) != 0, "no permission for busy locks");
        IS_PERMITTED.store(true, Relaxed);
    }
}

/// Keeps the scheduler from preempting the thread until as many calls to [`enable`] follow.
pub fn disable() {
    check_permission();
    with_thread_local_region(|region| {
        let count = region.disable_count.load(Relaxed);
        let count = count.checked_add(1).expect("too many busy locks");
        region.disable_count.store(count, SeqCst);
    });
}

/// Undoes one call to [`disable`]. The last one makes up for a preemption that was due.
pub fn enable() {
    let was_interrupted = with_thread_local_region(|region| {
        let count = region.disable_count.load(Relaxed) - 1;
        region.disable_count.store(count, SeqCst);
        count == 0 && region.interrupt_flag.load(SeqCst) != 0
    });
    if was_interrupted {
        synchronize_preemption_state();
    }
}

/// Waits a while for a change of a lock that had the value `seen`.
pub fn relax(lock: &AtomicU32, seen: u32) {
    #[cfg(target_os = "horizon")]
    #[allow(unsafe_code)]
    // SAFETY: This only reads the lock. The exclusive load makes the core wake up when another one
    // writes to it.
    unsafe {
        core::arch::asm!(
            "ldaxr {value:w}, [{lock}]",
            "cmp {value:w}, {seen:w}",
            "b.ne 2f",
            "wfe",
            "2:",
            "clrex",
            lock = in(reg) lock.as_ptr(),
            seen = in(reg) seen,
            value = out(reg) _,
            options(nostack)
        );
    }
    #[cfg(not(target_os = "horizon"))]
    if lock.load(SeqCst) == seen {
        ams_svc_user::sleep_thread(ams_svc::YieldType::WITH_CORE_MIGRATION.0);
    }
}
