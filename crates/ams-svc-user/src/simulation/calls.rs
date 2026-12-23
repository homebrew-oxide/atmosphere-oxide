// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The calls with the signatures that they have on Horizon.

use core::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::string::String;

use ams_results::{Result, svc};
use ams_svc::{
    ArbitrationType, BreakReason, Handle, InfoType, InterruptType, MemoryAttribute, MemoryInfo,
    MemoryPermission, PageInfo, SignalType, ThreadActivity, YieldType,
};

use super::kernel::{Entry, Wait, key};
use super::{current_process, outside};
use crate::OwnedHandle;

fn owned(handle: u32) -> OwnedHandle {
    // SAFETY: Only called with new handles.
    unsafe { OwnedHandle::from_raw(Handle(handle)) }
}

/// Runs the call in the current simulation. Returns the second value when there is none, and the
/// third while the test ends.
macro_rules! call {
    ($kernel:ident => $call:expr, outside $outside:expr, ending $ending:expr) => {{
        let Some(process) = current_process() else {
            return $outside;
        };
        let Some(mut $kernel) = process.enter_kernel() else {
            return $ending;
        };
        let result = $call;
        drop($kernel);
        process.preempt();
        result
    }};
}

/// Creates a thread. It runs on a stack of the host.
///
/// # Safety
///
/// `argument` must be what `entry` expects.
#[doc(alias = "CreateThread")]
pub unsafe fn create_thread(
    entry: Entry,
    argument: usize,
    _stack_top: *mut u8,
    priority: i32,
    _core: i32,
) -> Result<OwnedHandle> {
    let process = current_process().expect(outside::NO_KERNEL);
    let thread = process.lock().create_thread(entry, argument, priority)?;
    Ok(owned(thread))
}

/// Starts a new thread.
#[doc(alias = "StartThread")]
pub fn start_thread(thread: Handle) -> Result {
    let process = current_process().expect(outside::NO_KERNEL);
    process.lock().start_thread(thread, &process)?;
    process.preempt();
    Ok(())
}

/// Exits the current thread by unwinding.
///
/// # Safety
///
/// Nothing may use the stack of the thread any more.
#[doc(alias = "ExitThread")]
pub unsafe fn exit_thread() -> ! {
    current_process().expect(outside::NO_KERNEL).exit_thread()
}

/// Sleeps, or yields if the time is a [`YieldType`].
#[doc(alias = "SleepThread")]
pub fn sleep_thread(nanoseconds: i64) {
    let Some(process) = current_process() else {
        return outside::sleep(nanoseconds);
    };
    if nanoseconds <= YieldType::WITHOUT_CORE_MIGRATION.0 {
        process.yield_thread();
    } else if let Some(kernel) = process.enter_kernel() {
        let _ = process.block(kernel, Wait::Sleep, nanoseconds);
    }
}

/// Returns the priority of a thread.
#[doc(alias = "GetThreadPriority")]
pub fn thread_priority(thread: Handle) -> Result<i32> {
    let process = current_process().expect(outside::NO_KERNEL);
    process.lock().priority(thread)
}

/// Sets the priority of a thread.
#[doc(alias = "SetThreadPriority")]
pub fn set_thread_priority(thread: Handle, priority: u32) -> Result {
    let process = current_process().expect(outside::NO_KERNEL);
    process
        .lock()
        .set_priority(thread, priority.cast_signed())?;
    process.preempt();
    Ok(())
}

/// Returns the ideal core and the allowed cores of a thread.
#[doc(alias = "GetThreadCoreMask")]
pub fn thread_core_mask(_thread: Handle) -> Result<(i32, u64)> {
    Ok((0, 1))
}

/// Returns the core that runs the current thread.
#[doc(alias = "GetCurrentProcessorNumber")]
pub fn current_processor_number() -> u32 {
    0
}

/// Returns the ID of a thread.
#[doc(alias = "GetThreadId")]
pub fn thread_id(thread: Handle) -> Result<u64> {
    let process = current_process().expect(outside::NO_KERNEL);
    process.lock().thread_id(thread)
}

/// Pauses or resumes a thread.
#[doc(alias = "SetThreadActivity")]
pub fn set_thread_activity(thread: Handle, activity: ThreadActivity) -> Result {
    let process = current_process().expect(outside::NO_KERNEL);
    let is_paused = activity == ThreadActivity::PAUSED;
    process.lock().set_paused(thread, is_paused)?;
    process.preempt();
    Ok(())
}

/// Creates an event and returns its writable and readable ends.
#[doc(alias = "CreateEvent")]
pub fn create_event() -> Result<(OwnedHandle, OwnedHandle)> {
    let process = current_process().expect(outside::NO_KERNEL);
    let mut kernel = process.lock();
    let event = kernel.create_event(None);
    let writable = kernel.add_event_handle(event, true);
    let readable = kernel.add_event_handle(event, false);
    Ok((owned(writable), owned(readable)))
}

/// Creates an event that [`raise_interrupt`](super::raise_interrupt) signals.
#[doc(alias = "CreateInterruptEvent")]
pub fn create_interrupt_event(interrupt: i32, _kind: InterruptType) -> Result<OwnedHandle> {
    let process = current_process().expect(outside::NO_KERNEL);
    let mut kernel = process.lock();
    let event = kernel.create_event(Some(interrupt));
    let readable = kernel.add_event_handle(event, false);
    Ok(owned(readable))
}

/// Signals an event.
#[doc(alias = "SignalEvent")]
pub fn signal_event(event: Handle) -> Result {
    call!(kernel => kernel.signal_event(event), outside outside::unsupported(), ending Ok(()))
}

/// Clears an event.
#[doc(alias = "ClearEvent")]
pub fn clear_event(event: Handle) -> Result {
    call!(kernel => kernel.clear_event(event), outside outside::unsupported(), ending Ok(()))
}

/// Clears an event, and fails if it was not signaled.
#[doc(alias = "ResetSignal")]
pub fn reset_signal(handle: Handle) -> Result {
    call!(kernel => kernel.reset_signal(handle), outside outside::unsupported(), ending Ok(()))
}

/// Closes a handle.
///
/// # Safety
///
/// Nothing may use the handle any more.
#[doc(alias = "CloseHandle")]
pub unsafe fn close_handle(handle: Handle) -> Result {
    call!(kernel => kernel.close(handle), outside Ok(()), ending Ok(()))
}

/// Waits for any of up to 64 objects and returns its index.
#[doc(alias = "WaitSynchronization")]
pub fn wait_synchronization(handles: &[Handle], timeout: i64) -> Result<usize> {
    let process = current_process().expect(outside::NO_KERNEL);
    let Some(mut kernel) = process.enter_kernel() else {
        return Ok(0);
    };
    match kernel.begin_wait_for_objects(handles, timeout) {
        Ok(wait) => process.block(kernel, wait, timeout),
        Err(result) => result,
    }
}

/// Waits for one object.
#[doc(alias = "WaitSynchronizationSingle")]
pub fn wait_synchronization_single(handle: Handle, timeout: i64) -> Result {
    wait_synchronization(&[handle], timeout).map(drop)
}

/// Ends the wait of a thread in [`wait_synchronization`], or its next one.
#[doc(alias = "CancelSynchronization")]
pub fn cancel_synchronization(thread: Handle) -> Result {
    call!(kernel => kernel.cancel_wait(thread), outside outside::unsupported(), ending Ok(()))
}

/// Waits until the owner of a lock hands it over.
#[doc(alias = "ArbitrateLock")]
pub fn arbitrate_lock(owner: Handle, tag: &AtomicU32, _own: Handle) -> Result {
    let Some(process) = current_process() else {
        std::thread::yield_now();
        return Ok(());
    };
    let Some(kernel) = process.enter_kernel() else {
        // The owner never runs again.
        tag.store(0, SeqCst);
        return Ok(());
    };
    if tag.load(SeqCst) != owner.0 | Handle::WAIT_MASK {
        return Ok(());
    }
    let wait = Wait::Lock { tag: key(tag) };
    process.block(kernel, wait, -1).map(|_| ())
}

/// Hands a lock to the next waiting thread.
#[doc(alias = "ArbitrateUnlock")]
pub fn arbitrate_unlock(tag: &AtomicU32) -> Result {
    call!(
        kernel => kernel.release_lock(tag),
        outside { tag.store(0, SeqCst); Ok(()) },
        ending { tag.store(0, SeqCst); Ok(()) }
    );
    Ok(())
}

/// Releases a lock and waits on a key. The thread has the lock again when this succeeds, and does
/// not have it after a timeout.
#[doc(alias = "WaitProcessWideKeyAtomic")]
pub fn wait_process_wide_key(
    tag: &AtomicU32,
    address: &AtomicU32,
    own: Handle,
    timeout: i64,
) -> Result {
    let Some(process) = current_process() else {
        return outside::wait_for_key(tag, own, timeout);
    };
    let Some(mut kernel) = process.enter_kernel() else {
        return Ok(());
    };
    kernel.release_lock(tag);
    if timeout == 0 {
        return Err(svc::TIMED_OUT);
    }
    address.store(1, SeqCst);
    let wait = Wait::Key {
        key: key(address),
        tag: key(tag),
    };
    process.block(kernel, wait, timeout).map(|_| ())
}

/// Wakes threads that wait on a key. A count that is not positive wakes all of them.
#[doc(alias = "SignalProcessWideKey")]
pub fn signal_process_wide_key(address: &AtomicU32, count: i32) {
    let Some(process) = current_process() else {
        return;
    };
    if let Some(mut kernel) = process.enter_kernel() {
        kernel.signal_key(address, count);
        drop(kernel);
        process.preempt();
    }
}

/// Waits for a signal to an address if its value compares to `value` as `kind` says.
#[doc(alias = "WaitForAddress")]
pub fn wait_for_address(
    address: &AtomicU32,
    kind: ArbitrationType,
    value: i32,
    timeout: i64,
) -> Result {
    let should_wait = || {
        let current = address.load(SeqCst).cast_signed();
        match kind {
            ArbitrationType::WAIT_IF_LESS_THAN => current < value,
            ArbitrationType::DECREMENT_AND_WAIT_IF_LESS_THAN => {
                let should_wait = current < value;
                if should_wait {
                    address.fetch_sub(1, SeqCst);
                }
                should_wait
            }
            ArbitrationType::WAIT_IF_EQUAL => current == value,
            _ => panic!("{kind:?} is not simulated"),
        }
    };
    let Some(process) = current_process() else {
        return outside::poll_address(should_wait, timeout);
    };
    let Some(kernel) = process.enter_kernel() else {
        return Ok(());
    };
    if !should_wait() {
        return Err(svc::INVALID_STATE);
    }
    if timeout == 0 {
        return Err(svc::TIMED_OUT);
    }
    let wait = Wait::Address(key(address));
    process.block(kernel, wait, timeout).map(|_| ())
}

/// Wakes threads that wait for an address, after changing the value as `kind` says. A count that is
/// not positive wakes all of them.
#[doc(alias = "SignalToAddress")]
pub fn signal_to_address(address: &AtomicU32, kind: SignalType, value: i32, count: i32) -> Result {
    call!(
        kernel => kernel.signal_address(address, kind, value, count),
        outside outside::signal_address(address, kind, value),
        ending outside::signal_address(address, kind, value)
    )
}

/// Returns the system tick.
#[doc(alias = "GetSystemTick")]
pub fn system_tick() -> i64 {
    let nanoseconds = match current_process() {
        Some(process) => process.lock().now,
        None => outside::now(),
    };
    // The tick starts at one, because zero means "expired" to some code.
    (i128::from(nanoseconds) * 12 / 625) as i64 + 1
}

/// Tells the kernel that the thread can be preempted again.
#[doc(alias = "SynchronizePreemptionState")]
pub fn synchronize_preemption_state() {
    if let Some(process) = current_process() {
        process.preempt();
    }
}

/// Reports a break by panicking.
#[doc(alias = "Break")]
pub fn break_process(reason: BreakReason, data: &[u8]) -> Result {
    if reason.0 & BreakReason::NOTIFICATION_ONLY_FLAG.0 != 0 {
        return Ok(());
    }
    panic!("the program called break: {reason:?}, {data:02x?}")
}

/// Exits the process by panicking.
#[doc(alias = "ExitProcess")]
pub fn exit_process() -> ! {
    panic!("the program exited the process")
}

/// Prints text.
#[doc(alias = "OutputDebugString")]
pub fn output_debug_string(text: &[u8]) -> Result {
    std::print!("{}", String::from_utf8_lossy(text));
    Ok(())
}

/// Returns a property of the kernel, a process or a thread.
#[doc(alias = "GetInfo")]
pub fn info(kind: InfoType, handle: Handle, sub_kind: u64) -> Result<u64> {
    let Some(process) = current_process() else {
        return outside::info(kind, sub_kind);
    };
    let _ = handle;
    let memory = process.lock().memory.info(kind);
    memory.map_or_else(|| outside::info(kind, sub_kind), Ok)
}

/// Resizes the heap and returns its address. The size must be a multiple of 0x200000.
///
/// # Safety
///
/// Shrinking the heap unmaps its end, which must not be in use.
#[doc(alias = "SetHeapSize")]
pub unsafe fn set_heap_size(size: usize) -> Result<*mut u8> {
    let process = current_process().expect(outside::NO_KERNEL);
    process.lock().memory.set_heap_size(size)
}

/// Sets the permission of a page-aligned range to none, read or read and write.
///
/// # Safety
///
/// No live reference may need an access that the new permission forbids.
#[doc(alias = "SetMemoryPermission")]
pub unsafe fn set_memory_permission(
    address: *mut u8,
    size: usize,
    permission: MemoryPermission,
) -> Result {
    let Some(process) = current_process() else {
        return Ok(());
    };
    process
        .lock()
        .memory
        .set_permission(address.addr(), size, permission)
}

/// Changes attributes of a page-aligned range.
///
/// # Safety
///
/// Code that accesses the range must cope with the new attributes.
#[doc(alias = "SetMemoryAttribute")]
pub unsafe fn set_memory_attribute(
    address: *mut u8,
    size: usize,
    mask: MemoryAttribute,
    value: MemoryAttribute,
) -> Result {
    let Some(process) = current_process() else {
        return Ok(());
    };
    process
        .lock()
        .memory
        .set_attribute(address.addr(), size, mask, value)
}

/// Returns the mapping that contains an address, and its page information.
#[doc(alias = "QueryMemory")]
pub fn query_memory(address: usize) -> Result<(MemoryInfo, PageInfo)> {
    let process = current_process().expect(outside::NO_KERNEL);
    let info = process.lock().memory.query(address);
    Ok((info, PageInfo::default()))
}

/// Maps memory in the alias region.
///
/// # Safety
///
/// The destination must be unused address space.
#[doc(alias = "MapPhysicalMemory")]
pub unsafe fn map_physical_memory(address: *mut u8, size: usize) -> Result {
    let process = current_process().expect(outside::NO_KERNEL);
    process.lock().memory.map_alias(address.addr(), size)
}

/// Undoes [`map_physical_memory`].
///
/// # Safety
///
/// Nothing may access the mapping any more.
#[doc(alias = "UnmapPhysicalMemory")]
pub unsafe fn unmap_physical_memory(address: *mut u8, size: usize) -> Result {
    let process = current_process().expect(outside::NO_KERNEL);
    process.lock().memory.unmap_alias(address.addr(), size)
}
