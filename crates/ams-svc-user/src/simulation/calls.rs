// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The calls with the signatures that they have on Horizon.

use core::ffi::CStr;
use core::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::string::String;

use ams_results::{Result, svc};
use ams_svc::aarch64::ThreadContext;
use ams_svc::lp64::DebugEventInfo;
use ams_svc::{
    ArbitrationType, BreakReason, ContinueFlag, DebugThreadParam, Handle,
    HardwareBreakPointRegisterName, InfoType, InterruptType, MemoryAttribute, MemoryInfo,
    MemoryPermission, MemoryState, PageInfo, SignalType, ThreadActivity, ThreadContextFlag,
    YieldType,
};

pub use super::address::{descriptor_address, descriptor_pointer};
use super::kernel::{Entry, Object, Wait, key};
use super::message::Message;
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
pub fn thread_core_mask(thread: Handle) -> Result<(i32, u64)> {
    match current_process() {
        Some(process) => process.lock().core_mask(thread),
        None => Ok((0, 1)),
    }
}

/// Sets the ideal core and the allowed cores of a thread.
#[doc(alias = "SetThreadCoreMask")]
pub fn set_thread_core_mask(thread: Handle, preferred_core: i32, mask: u64) -> Result {
    let process = current_process().expect(outside::NO_KERNEL);
    process.lock().set_core_mask(thread, preferred_core, mask)
}

/// Returns the core that runs the current thread.
#[doc(alias = "GetCurrentProcessorNumber")]
pub fn current_processor_number() -> u32 {
    current_process().map_or(0, |process| process.lock().current_core())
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
    let writable = kernel.add_handle(Object::WritableEvent(event));
    let readable = kernel.add_handle(Object::ReadableEvent(event));
    Ok((owned(writable), owned(readable)))
}

/// Creates an event that [`raise_interrupt`](super::raise_interrupt) signals.
#[doc(alias = "CreateInterruptEvent")]
pub fn create_interrupt_event(interrupt: i32, _kind: InterruptType) -> Result<OwnedHandle> {
    let process = current_process().expect(outside::NO_KERNEL);
    let mut kernel = process.lock();
    let event = kernel.create_event(Some(interrupt));
    let readable = kernel.add_handle(Object::ReadableEvent(event));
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
    let objects = kernel.open_waitable(handles)?;
    let result = process.wait_for(kernel, &objects, timeout);
    process.close_objects(&objects);
    result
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

/// Returns the ID of the process.
#[doc(alias = "GetProcessId")]
pub fn process_id(handle: Handle) -> Result<u64> {
    let process = current_process().expect(outside::NO_KERNEL);
    process.lock().process_id(handle)
}

/// Creates a session and returns its server and client ends.
///
/// # Panics
///
/// Panics for a light session, which is not simulated.
#[doc(alias = "CreateSession")]
pub fn create_session(is_light: bool, _name: u64) -> Result<(OwnedHandle, OwnedHandle)> {
    assert!(!is_light, "{}", outside::NO_LIGHT_SESSIONS);
    let process = current_process().expect(outside::NO_KERNEL);
    let (server, client) = process.lock().create_session();
    Ok((owned(server), owned(client)))
}

/// Creates a port and returns its server and client ends.
///
/// # Panics
///
/// Panics for a port of light sessions, which are not simulated.
#[doc(alias = "CreatePort")]
pub fn create_port(
    max_sessions: i32,
    is_light: bool,
    _name: Option<&CStr>,
) -> Result<(OwnedHandle, OwnedHandle)> {
    assert!(!is_light, "{}", outside::NO_LIGHT_SESSIONS);
    let process = current_process().expect(outside::NO_KERNEL);
    let (server, client) = process.lock().create_port(max_sessions)?;
    Ok((owned(server), owned(client)))
}

/// Returns the name of a port if it is not too long.
fn port_name(name: &CStr) -> Result<&[u8]> {
    const MAX_LENGTH: usize = 11;
    let name = name.to_bytes();
    match name.len() {
        ..=MAX_LENGTH => Ok(name),
        _ => Err(svc::OUT_OF_RANGE),
    }
}

/// Creates a named port. A session limit of zero removes it and returns no handle.
#[doc(alias = "ManageNamedPort")]
pub fn manage_named_port(name: &CStr, max_sessions: i32) -> Result<Option<OwnedHandle>> {
    let process = current_process().expect(outside::NO_KERNEL);
    let mut kernel = process.lock();
    let name = port_name(name)?;
    if max_sessions == 0 {
        return kernel.remove_port_name(name).map(|()| None);
    }
    let server = kernel.create_named_port(name, max_sessions)?;
    Ok(Some(owned(server)))
}

/// Connects to a named port. Names have at most 11 characters.
#[doc(alias = "ConnectToNamedPort")]
pub fn connect_to_named_port(name: &CStr) -> Result<OwnedHandle> {
    let process = current_process().expect(outside::NO_KERNEL);
    let mut kernel = process.lock();
    let port = kernel.port_names.get(port_name(name)?).copied();
    let session = kernel.connect(port.ok_or(svc::NOT_FOUND)?)?;
    drop(kernel);
    process.preempt();
    Ok(owned(session))
}

/// Connects to a port.
#[doc(alias = "ConnectToPort")]
pub fn connect_to_port(port: Handle) -> Result<OwnedHandle> {
    let process = current_process().expect(outside::NO_KERNEL);
    let mut kernel = process.lock();
    let Object::ClientPort(port) = kernel.object(port)? else {
        return Err(svc::INVALID_HANDLE);
    };
    let session = kernel.connect(port)?;
    drop(kernel);
    process.preempt();
    Ok(owned(session))
}

/// Accepts a session on a port.
#[doc(alias = "AcceptSession")]
pub fn accept_session(port: Handle) -> Result<OwnedHandle> {
    let process = current_process().expect(outside::NO_KERNEL);
    let session = process.lock().accept_session(port)?;
    Ok(owned(session))
}

fn send_request(session: Handle, message: Message) -> Result {
    let process = current_process().expect(outside::NO_KERNEL);
    match process.enter_kernel() {
        Some(kernel) => process.request(kernel, session, message),
        // The server never runs again.
        None => Err(svc::SESSION_CLOSED),
    }
}

/// Sends the message in thread-local storage and waits for the response.
///
/// # Safety
///
/// The message must be valid, and the memory that its descriptors name must stay valid for the
/// access that they grant.
#[doc(alias = "SendSyncRequest")]
pub unsafe fn send_sync_request(session: Handle) -> Result {
    send_request(session, Message::of_current_thread())
}

/// Sends the message in a page-aligned buffer and waits for the response.
///
/// # Safety
///
/// The message must be valid, and the memory that its descriptors name must stay valid for the
/// access that they grant.
#[doc(alias = "SendSyncRequestWithUserBuffer")]
pub unsafe fn send_sync_request_with_user_buffer(buffer: &mut [u8], session: Handle) -> Result {
    // SAFETY: The buffer is borrowed until the request is done.
    let message = unsafe { Message::from_user_memory(buffer.as_mut_ptr(), buffer.len()) }?;
    send_request(session, message)
}

/// Sends the message in a page-aligned buffer and returns an event for the response.
///
/// # Safety
///
/// The message must be valid, and the memory that its descriptors name must stay valid for the
/// access that they grant. The buffer must stay valid and unused
/// until the event is signalled.
#[doc(alias = "SendAsyncRequestWithUserBuffer")]
pub unsafe fn send_async_request_with_user_buffer(
    buffer: *mut u8,
    size: usize,
    session: Handle,
) -> Result<OwnedHandle> {
    // SAFETY: The caller keeps the buffer until the request is done.
    let message = unsafe { Message::from_user_memory(buffer, size) }?;
    let process = current_process().expect(outside::NO_KERNEL);
    let event = process.lock().send_async_request(session, message)?;
    process.preempt();
    Ok(owned(event))
}

fn reply_and_receive_message(
    message: Message,
    handles: &[Handle],
    reply_target: Handle,
    timeout: i64,
) -> (Result, i32) {
    let process = current_process().expect(outside::NO_KERNEL);
    let Some(mut kernel) = process.enter_kernel() else {
        // The clients never run again.
        return (Err(svc::SESSION_CLOSED), -1);
    };
    let objects = match kernel.open_waitable(handles) {
        Ok(objects) => objects,
        Err(error) => return (Err(error), -1),
    };
    let result = process.reply_and_receive(kernel, message, &objects, reply_target, timeout);
    process.close_objects(&objects);
    result
}

/// Replies with the message in thread-local storage, then waits for a request on any handle and
/// returns its index.
///
/// The index is valid even for some errors, such as a closed session. It is -1 for the others.
///
/// # Safety
///
/// The message must be valid, and the memory that its descriptors name must stay valid for the
/// access that they grant. Received descriptors are only valid until the reply.
#[doc(alias = "ReplyAndReceive")]
pub unsafe fn reply_and_receive(
    handles: &[Handle],
    reply_target: Handle,
    timeout: i64,
) -> (Result, i32) {
    let message = Message::of_current_thread();
    reply_and_receive_message(message, handles, reply_target, timeout)
}

/// Like [`reply_and_receive`], with the message in a page-aligned buffer.
///
/// # Safety
///
/// The message must be valid, and the memory that its descriptors name must stay valid for the
/// access that they grant. Received descriptors are only valid until the reply.
#[doc(alias = "ReplyAndReceiveWithUserBuffer")]
pub unsafe fn reply_and_receive_with_user_buffer(
    buffer: &mut [u8],
    handles: &[Handle],
    reply_target: Handle,
    timeout: i64,
) -> (Result, i32) {
    // SAFETY: The buffer is borrowed for the call, which does not use it afterwards.
    match unsafe { Message::from_user_memory(buffer.as_mut_ptr(), buffer.len()) } {
        Ok(message) => reply_and_receive_message(message, handles, reply_target, timeout),
        Err(error) => (Err(error), -1),
    }
}

/// Waits until the owner of a lock hands it over.
#[doc(alias = "ArbitrateLock")]
pub fn arbitrate_lock(owner: Handle, tag: &AtomicU32, _own: Handle) -> Result {
    let process = match current_process() {
        Some(process) if !outside::owns(owner.0) => process,
        _ => {
            std::thread::yield_now();
            return Ok(());
        }
    };
    let Some(kernel) = process.enter_kernel() else {
        // The owner never runs again.
        tag.store(0, SeqCst);
        return Ok(());
    };
    if tag.load(SeqCst) != owner.0 | Handle::WAIT_MASK {
        return Ok(());
    }
    if !kernel.is_thread(owner.0) {
        return Err(svc::INVALID_HANDLE);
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
    let mut kernel = process.lock();
    if let Some(result) = kernel.other_process_info(handle, kind) {
        return result;
    }
    if let Some(value) = kernel.info.get(&(kind, sub_kind)) {
        return Ok(*value);
    }
    let memory = kernel.memory.info(kind);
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

/// Returns the mapping that contains an address of this process, which is the only one.
#[doc(alias = "QueryProcessMemory")]
pub fn query_process_memory(process: Handle, address: u64) -> Result<(MemoryInfo, PageInfo)> {
    match process {
        Handle::CURRENT_PROCESS => query_memory(address as usize),
        _ => Err(svc::INVALID_HANDLE),
    }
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

/// Maps unsafe memory, which the GPU can access, under the same conditions as
/// [`map_shared_memory`].
///
/// # Safety
///
/// The destination must be unused address space.
#[doc(alias = "MapPhysicalMemoryUnsafe")]
pub unsafe fn map_physical_memory_unsafe(address: *mut u8, size: usize) -> Result {
    let process = current_process().expect(outside::NO_KERNEL);
    let memory = &mut process.lock().memory;
    memory.map_pages(address.addr(), size, MemoryState::NORMAL)
}

/// Undoes [`map_physical_memory_unsafe`].
///
/// # Safety
///
/// Nothing may access the mapping any more.
#[doc(alias = "UnmapPhysicalMemoryUnsafe")]
pub unsafe fn unmap_physical_memory_unsafe(address: *mut u8, size: usize) -> Result {
    let process = current_process().expect(outside::NO_KERNEL);
    let memory = &mut process.lock().memory;
    memory.unmap_pages(address.addr(), size, MemoryState::NORMAL)
}

/// Maps insecure memory, under the same conditions as [`map_shared_memory`].
///
/// # Safety
///
/// The destination must be unused address space.
#[doc(alias = "MapInsecurePhysicalMemory")]
pub unsafe fn map_insecure_physical_memory(address: *mut u8, size: usize) -> Result {
    let process = current_process().expect(outside::NO_KERNEL);
    let memory = &mut process.lock().memory;
    memory.map_pages(address.addr(), size, MemoryState::INSECURE)
}

/// Undoes [`map_insecure_physical_memory`].
///
/// # Safety
///
/// Nothing may access the mapping any more.
#[doc(alias = "UnmapInsecurePhysicalMemory")]
pub unsafe fn unmap_insecure_physical_memory(address: *mut u8, size: usize) -> Result {
    let process = current_process().expect(outside::NO_KERNEL);
    let memory = &mut process.lock().memory;
    memory.unmap_pages(address.addr(), size, MemoryState::INSECURE)
}

/// Creates shared memory.
#[doc(alias = "CreateSharedMemory")]
pub fn create_shared_memory(
    size: usize,
    local: MemoryPermission,
    remote: MemoryPermission,
) -> Result<OwnedHandle> {
    let process = current_process().expect(outside::NO_KERNEL);
    let memory = process.lock().create_shared_memory(size, local, remote)?;
    Ok(owned(memory))
}

/// Maps shared memory. The permission can be the one of either side.
///
/// The address must be in the ASLR region. An address that does not fit the pages of the host,
/// which can be larger, counts as used.
///
/// # Safety
///
/// The destination must be unused address space.
#[doc(alias = "MapSharedMemory")]
pub unsafe fn map_shared_memory(
    memory: Handle,
    address: *mut u8,
    size: usize,
    permission: MemoryPermission,
) -> Result {
    let process = current_process().expect(outside::NO_KERNEL);
    process
        .lock()
        .map_shared_memory(memory, address.addr(), size, permission)
}

/// Unmaps shared memory.
///
/// # Safety
///
/// Nothing may access the mapping any more.
#[doc(alias = "UnmapSharedMemory")]
pub unsafe fn unmap_shared_memory(memory: Handle, address: *mut u8, size: usize) -> Result {
    let process = current_process().expect(outside::NO_KERNEL);
    process
        .lock()
        .unmap_shared_memory(memory, address.addr(), size)
}

/// Creates transfer memory from a page-aligned range. The process keeps only `permission` until the
/// handle closes.
///
/// # Safety
///
/// The caller must own the range, must not use it beyond `permission` while the handle is open, and
/// must expect other processes to change it.
#[doc(alias = "CreateTransferMemory")]
pub unsafe fn create_transfer_memory(
    address: *mut u8,
    size: usize,
    permission: MemoryPermission,
) -> Result<OwnedHandle> {
    let process = current_process().expect(outside::NO_KERNEL);
    let address = address.expose_provenance();
    let memory = process
        .lock()
        .create_transfer_memory(address, size, permission)?;
    Ok(owned(memory))
}

/// Maps transfer memory, under the same conditions as [`map_shared_memory`].
///
/// # Safety
///
/// The destination must be unused address space.
#[doc(alias = "MapTransferMemory")]
pub unsafe fn map_transfer_memory(
    memory: Handle,
    address: *mut u8,
    size: usize,
    permission: MemoryPermission,
) -> Result {
    let process = current_process().expect(outside::NO_KERNEL);
    process
        .lock()
        .map_transfer_memory(memory, address.addr(), size, permission)
}

/// Unmaps transfer memory.
///
/// # Safety
///
/// Nothing may access the mapping any more.
#[doc(alias = "UnmapTransferMemory")]
pub unsafe fn unmap_transfer_memory(memory: Handle, address: *mut u8, size: usize) -> Result {
    let process = current_process().expect(outside::NO_KERNEL);
    process
        .lock()
        .unmap_transfer_memory(memory, address.addr(), size)
}

/// Attaches to a process from [`add_process`](super::add_process).
#[doc(alias = "DebugActiveProcess")]
pub fn debug_active_process(process_id: u64) -> Result<OwnedHandle> {
    let process = current_process().expect(outside::NO_KERNEL);
    let debug = process.lock().debug_active_process(process_id)?;
    Ok(owned(debug))
}

/// Breaks into a debugged process.
#[doc(alias = "BreakDebugProcess")]
pub fn break_debug_process(debug: Handle) -> Result {
    call!(kernel => kernel.break_debug_process(debug), outside outside::unsupported(), ending Ok(()))
}

/// Terminates a debugged process.
#[doc(alias = "TerminateDebugProcess")]
pub fn terminate_debug_process(debug: Handle) -> Result {
    call!(kernel => kernel.terminate_debug_process(debug), outside outside::unsupported(), ending Ok(()))
}

/// Returns the next event of a debugged process.
#[doc(alias = "GetDebugEvent")]
pub fn debug_event(debug: Handle) -> Result<DebugEventInfo> {
    let process = current_process().expect(outside::NO_KERNEL);
    process.lock().debug_event(debug)
}

/// Continues threads of a debugged process.
#[doc(alias = "ContinueDebugEvent")]
pub fn continue_debug_event(debug: Handle, flags: ContinueFlag, thread_ids: &[u64]) -> Result {
    call!(
        kernel => kernel.continue_debug_event(debug, flags, thread_ids),
        outside outside::unsupported(),
        ending Ok(())
    )
}

/// Continues a thread of a debugged process.
#[doc(alias = "LegacyContinueDebugEvent")]
pub fn legacy_continue_debug_event(debug: Handle, flags: u32, thread_id: u64) -> Result {
    continue_debug_event(debug, ContinueFlag::from_bits_retain(flags), &[thread_id])
}

/// Fills a list with process IDs and returns the number of processes.
#[doc(alias = "GetProcessList")]
pub fn process_list(ids: &mut [u64]) -> Result<usize> {
    let process = current_process().expect(outside::NO_KERNEL);
    Ok(process.lock().process_list(ids))
}

/// Fills a list with thread IDs of a debugged process and returns the number of threads.
#[doc(alias = "GetThreadList")]
pub fn thread_list(ids: &mut [u64], debug: Handle) -> Result<usize> {
    let process = current_process().expect(outside::NO_KERNEL);
    process.lock().thread_list(ids, debug)
}

/// Returns register groups of a debugged thread.
#[doc(alias = "GetDebugThreadContext")]
pub fn debug_thread_context(
    debug: Handle,
    thread_id: u64,
    groups: ThreadContextFlag,
) -> Result<ThreadContext> {
    let process = current_process().expect(outside::NO_KERNEL);
    process
        .lock()
        .debug_thread_context(debug, thread_id, groups)
}

/// Sets register groups of a debugged thread.
///
/// # Safety
///
/// If the thread belongs to this process, it must be able to continue with the new registers.
#[doc(alias = "SetDebugThreadContext")]
pub unsafe fn set_debug_thread_context(
    debug: Handle,
    thread_id: u64,
    context: &ThreadContext,
    groups: ThreadContextFlag,
) -> Result {
    let process = current_process().expect(outside::NO_KERNEL);
    process
        .lock()
        .set_debug_thread_context(debug, thread_id, context, groups)
}

/// Returns the mapping that contains an address of a debugged process.
#[doc(alias = "QueryDebugProcessMemory")]
pub fn query_debug_process_memory(debug: Handle, address: u64) -> Result<(MemoryInfo, PageInfo)> {
    let process = current_process().expect(outside::NO_KERNEL);
    let info = process.lock().query_debug_process_memory(debug, address)?;
    Ok((info, PageInfo::default()))
}

/// Reads memory of a debugged process.
#[doc(alias = "ReadDebugProcessMemory")]
pub fn read_debug_process_memory(buffer: &mut [u8], debug: Handle, address: u64) -> Result {
    let process = current_process().expect(outside::NO_KERNEL);
    process
        .lock()
        .read_debug_process_memory(buffer, debug, address)
}

/// Writes memory of a debugged process.
///
/// # Safety
///
/// If the process is this one, the caller must own the range.
#[doc(alias = "WriteDebugProcessMemory")]
pub unsafe fn write_debug_process_memory(debug: Handle, buffer: &[u8], address: u64) -> Result {
    let process = current_process().expect(outside::NO_KERNEL);
    process
        .lock()
        .write_debug_process_memory(debug, buffer, address)
}

/// Sets a hardware breakpoint register of the current core.
///
/// # Safety
///
/// The breakpoint must not disturb code that cannot handle it.
#[doc(alias = "SetHardwareBreakPoint")]
pub unsafe fn set_hardware_break_point(
    which: HardwareBreakPointRegisterName,
    flags: u64,
    value: u64,
) -> Result {
    let process = current_process().expect(outside::NO_KERNEL);
    process.lock().set_hardware_break_point(which, flags, value)
}

/// Returns a parameter of a debugged thread as a 64-bit and a 32-bit value.
#[doc(alias = "GetDebugThreadParam")]
pub fn debug_thread_param(
    debug: Handle,
    thread_id: u64,
    parameter: DebugThreadParam,
) -> Result<(u64, u32)> {
    let process = current_process().expect(outside::NO_KERNEL);
    process
        .lock()
        .debug_thread_param(debug, thread_id, parameter)
}
