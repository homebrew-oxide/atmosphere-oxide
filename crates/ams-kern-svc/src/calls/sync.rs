// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Handles, and waiting for the objects behind them.

use core::sync::atomic::Ordering::Relaxed;

use ams_kern::current;
use ams_kern::interrupt_event::InterruptEvent;
use ams_kern::object::ReadableEvent;
use ams_kern::process::Process;
use ams_kern::sync::WaitObjects;
use ams_kern::thread::Thread;
use ams_kern_arch::cpu;
use ams_kern_arch::user::ReadUser;
use ams_kern_base::slab::KRef;
use ams_kern_base::{sched, thread as control};
use ams_kern_core::scheduler::MAX_OBJECTS;
use ams_results::{Result, svc};
use ams_svc::{Handle, UserPointer};

use super::memory::check_array;
use super::object;
use crate::time;

/// Closes a handle.
#[doc(alias = "CloseHandle")]
pub fn close_handle(handle: Handle) -> Result {
    current::process().remove_handle(handle)
}

/// Clears an event or the signal of a process, which must be there.
#[doc(alias = "ResetSignal")]
pub fn reset_signal(handle: Handle) -> Result {
    if let Ok(ReadableEvent(event)) = object(handle) {
        return event.reset();
    }
    if let Ok(event) = object::<KRef<InterruptEvent>>(handle) {
        return event.reset();
    }
    let process: KRef<Process> = object(handle)?;
    process.reset()
}

/// Checks how many handles a call gets.
pub(super) fn handle_count(count: i32) -> Result<usize> {
    usize::try_from(count)
        .ok()
        .filter(|&count| count <= MAX_OBJECTS)
        .ok_or(svc::OUT_OF_RANGE)
}

/// Reads handles of the current process and adds their objects to the list.
#[doc(alias = "GetMultipleObjects")]
// The copy of the handles is not on the stack anymore while the thread waits.
#[inline(never)]
pub(super) fn open_objects(
    objects: &mut WaitObjects<'_>,
    handles: UserPointer<Handle>,
    count: usize,
) -> Result {
    if count == 0 {
        return Ok(());
    }
    check_array(handles.address(), count, size_of::<Handle>())?;
    let mut copy = [Handle::INVALID; MAX_OBJECTS];
    let copy = &mut copy[..count];
    handles.read_slice(copy)?;
    let process = current::process();
    for &handle in &*copy {
        objects.push(process.get(handle)?);
    }
    Ok(())
}

/// Returns an index as a process gets it, which is -1 for no index.
pub(super) fn index_or_none(index: Option<usize>) -> i32 {
    index.map_or(-1, |index| index as i32)
}

/// Waits until one of up to 64 objects is signaled.
#[doc(alias = "WaitSynchronization")]
pub fn wait_synchronization(
    out_index: &mut i32,
    handles: UserPointer<Handle>,
    count: i32,
    nanoseconds: i64,
) -> Result {
    let count = handle_count(count)?;
    let thread = current::thread();
    let mut objects = thread.wait_objects();
    open_objects(&mut objects, handles, count)?;
    let (index, result) = match objects.wait(time::timeout(nanoseconds)) {
        Ok(index) => (Some(index), Ok(())),
        // Whoever waits finds out with the next request.
        Err(failure) if failure.error == svc::SESSION_CLOSED => (failure.index, Ok(())),
        Err(failure) => (failure.index, Err(failure.error)),
    };
    *out_index = index_or_none(index);
    result
}

/// Ends the wait of a thread, or the next one if it does not wait.
#[doc(alias = "CancelSynchronization")]
pub fn cancel_synchronization(handle: Handle) -> Result {
    let thread: KRef<Thread> = object(handle)?;
    sched::lock().cancel_synchronization(thread.key());
    Ok(())
}

/// Says that a thread is ready to lose its core again, after an interrupt that
/// came while it had asked for none.
#[doc(alias = "SynchronizePreemptionState")]
pub fn synchronize_preemption_state() {
    let process = current::process();
    let current = control::current();
    let mut scheduler = sched::lock();
    let pinned = scheduler.pinned_thread(process.key(), cpu::current_core());
    if pinned != Some(current.key()) {
        return;
    }
    if let Some(region) = current.user_region() {
        region.interrupt_flag.store(0, Relaxed);
    }
    process.unpin_current_thread(&mut scheduler);
}
