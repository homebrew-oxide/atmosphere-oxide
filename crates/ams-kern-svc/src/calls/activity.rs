// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Pausing threads and processes.

use ams_kern::current;
use ams_kern::process::Process;
use ams_kern::thread::Thread;
use ams_kern_base::slab::KRef;
use ams_results::{Result, svc};
use ams_svc::{Handle, ProcessActivity, ThreadActivity};

use super::object;

/// Pauses another thread of the process or lets it continue.
#[doc(alias = "SetThreadActivity")]
pub fn set_thread_activity(handle: Handle, activity: ThreadActivity) -> Result {
    if !matches!(activity, ThreadActivity::RUNNABLE | ThreadActivity::PAUSED) {
        return Err(svc::INVALID_ENUM_VALUE);
    }
    let thread = own_thread(handle)?;
    if thread.is(&current::thread()) {
        return Err(svc::BUSY);
    }
    thread.set_activity(activity)
}

/// Pauses another process or lets it continue.
#[doc(alias = "SetProcessActivity")]
pub fn set_process_activity(handle: Handle, activity: ProcessActivity) -> Result {
    if !matches!(
        activity,
        ProcessActivity::RUNNABLE | ProcessActivity::PAUSED
    ) {
        return Err(svc::INVALID_ENUM_VALUE);
    }
    let process: KRef<Process> = object(handle)?;
    if process.is(&current::process()) {
        return Err(svc::BUSY);
    }
    process.set_activity(activity)
}

/// Checks that a thread belongs to the current process.
pub(super) fn check_own(thread: &Thread) -> Result {
    let process = thread.process();
    if process.is_some_and(|process| process.is(&current::process())) {
        Ok(())
    } else {
        Err(svc::INVALID_HANDLE)
    }
}

/// Returns the thread behind a handle, if it belongs to the current process.
pub(super) fn own_thread(handle: Handle) -> Result<KRef<Thread>> {
    let thread: KRef<Thread> = object(handle)?;
    check_own(&thread)?;
    Ok(thread)
}
