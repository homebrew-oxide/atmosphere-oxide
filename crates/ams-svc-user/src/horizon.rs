// SPDX-License-Identifier: GPL-2.0-only AND ISC
// Copyright (c) Atmosphère-NX
// Copyright 2017-2018 libnx Authors

//! The calls into the kernel.
//!
//! A call is `unsafe` when it can change or expose memory that Rust code relies on. All other calls
//! are safe, because a bad handle or value only makes the kernel return an error.

use core::arch::asm;
use core::ffi::CStr;
use core::sync::atomic::{AtomicU32, AtomicU64};

use ams_results::{Error, Result, svc};
use ams_svc::aarch64::ThreadContext;
use ams_svc::lp64::{
    DebugEventInfo, LastThreadContext, PhysicalMemoryInfo, SecureMonitorArguments,
};
use ams_svc::{
    ArbitrationType, BreakReason, CodeMemoryOperation, ContinueFlag, CreateProcessParameter,
    DebugThreadParam, DeviceName, Handle, HardwareBreakPointRegisterName, InfoType, InterruptType,
    IoPoolType, KernelDebugType, KernelTraceState, LastThreadInfoFlag, LimitableResource,
    MapDeviceAddressSpaceOption, MemoryAttribute, MemoryInfo, MemoryMapping, MemoryPermission,
    PageInfo, ProcessActivity, ProcessInfoType, SignalType, SystemInfoType, ThreadActivity,
    ThreadContextFlag,
};

use crate::OwnedHandle;

/// Issues a call with register inputs and evaluates to its result code. The named outputs are
/// assigned even when the call fails.
macro_rules! svc {
    ($id:literal $(, $input:tt = $value:expr)* $(=> $($output:tt = $variable:ident),+)?) => {{
        let code: u32;
        asm!(
            concat!("svc ", $id),
            $(in($input) $value,)*
            lateout("x0") code,
            $($(lateout($output) $variable,)+)?
            clobber_abi("C"),
        );
        Error::check(code)
    }};
}

fn owned(handle: u32) -> OwnedHandle {
    // SAFETY: only called with new handles that the kernel just returned.
    unsafe { OwnedHandle::from_raw(Handle(handle)) }
}

/// Resizes the heap and returns its address. The size must be a multiple of 0x200000.
///
/// # Safety
///
/// Shrinking the heap unmaps its end, which must not be in use.
#[doc(alias = "SetHeapSize")]
pub unsafe fn set_heap_size(size: usize) -> Result<*mut u8> {
    let address: *mut u8;
    // SAFETY: the caller upholds the contract.
    unsafe { svc!("0x1", "x1" = size => "x1" = address) }?;
    Ok(address)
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
    // SAFETY: the caller upholds the contract.
    unsafe { svc!("0x2", "x0" = address, "x1" = size, "x2" = permission.bits()) }
}

/// Sets the attributes in `mask` to `value` for a page-aligned range.
///
/// # Safety
///
/// The caller must own the range, and atomics must not be used on uncached memory.
#[doc(alias = "SetMemoryAttribute")]
pub unsafe fn set_memory_attribute(
    address: *mut u8,
    size: usize,
    mask: MemoryAttribute,
    value: MemoryAttribute,
) -> Result {
    // SAFETY: the caller upholds the contract.
    unsafe {
        svc!(
            "0x3",
            "x0" = address,
            "x1" = size,
            "x2" = mask.bits(),
            "x3" = value.bits()
        )
    }
}

/// Maps a range to a second address and takes away access to the first one.
///
/// # Safety
///
/// The caller must own the source range, and nothing may access it until it is unmapped again.
#[doc(alias = "MapMemory")]
pub unsafe fn map_memory(destination: *mut u8, source: *mut u8, size: usize) -> Result {
    // SAFETY: the caller upholds the contract.
    unsafe { svc!("0x4", "x0" = destination, "x1" = source, "x2" = size) }
}

/// Undoes [`map_memory`].
///
/// # Safety
///
/// Nothing may access the destination range any more.
#[doc(alias = "UnmapMemory")]
pub unsafe fn unmap_memory(destination: *mut u8, source: *mut u8, size: usize) -> Result {
    // SAFETY: the caller upholds the contract.
    unsafe { svc!("0x5", "x0" = destination, "x1" = source, "x2" = size) }
}

/// Returns the mapping that contains an address, and its page information.
#[doc(alias = "QueryMemory")]
pub fn query_memory(address: usize) -> Result<(MemoryInfo, PageInfo)> {
    let mut info = MemoryInfo::default();
    let page_info: u32;
    // SAFETY: the kernel writes one `MemoryInfo`, for which every bit pattern is valid.
    unsafe { svc!("0x6", "x0" = &raw mut info, "x2" = address => "x1" = page_info) }?;
    Ok((info, PageInfo { flags: page_info }))
}

/// Exits the process.
#[doc(alias = "ExitProcess")]
pub fn exit_process() -> ! {
    // SAFETY: the call does not return.
    unsafe { asm!("svc 0x7", options(noreturn)) }
}

/// Creates a suspended thread.
///
/// # Safety
///
/// `entry` must accept `argument`. The stack must stay mapped and unused until the thread has exited.
#[doc(alias = "CreateThread")]
pub unsafe fn create_thread(
    entry: extern "C-unwind" fn(usize) -> !,
    argument: usize,
    stack_top: *mut u8,
    priority: i32,
    core: i32,
) -> Result<OwnedHandle> {
    let handle: u32;
    // SAFETY: the caller upholds the contract.
    unsafe {
        svc!("0x8", "x1" = entry, "x2" = argument, "x3" = stack_top, "x4" = priority, "x5" = core => "x1" = handle)
    }?;
    Ok(owned(handle))
}

/// Starts a new thread.
#[doc(alias = "StartThread")]
pub fn start_thread(thread: Handle) -> Result {
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe { svc!("0x9", "x0" = thread.0) }
}

/// Exits the current thread.
///
/// # Safety
///
/// The stack frames of the thread disappear without running destructors. Nothing may borrow from them.
#[doc(alias = "ExitThread")]
pub unsafe fn exit_thread() -> ! {
    // SAFETY: the call does not return, and the caller gives up the stack.
    unsafe { asm!("svc 0xA", options(noreturn)) }
}

/// Sleeps for at least the given time. A [`YieldType`] as the time yields instead.
#[doc(alias = "SleepThread")]
pub fn sleep_thread(nanoseconds: i64) {
    // SAFETY: sleeping has no effect on memory.
    let _ = unsafe { svc!("0xB", "x0" = nanoseconds) };
}

/// Returns the priority of a thread.
#[doc(alias = "GetThreadPriority")]
pub fn thread_priority(thread: Handle) -> Result<i32> {
    let priority: i32;
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe { svc!("0xC", "x1" = thread.0 => "x1" = priority) }?;
    Ok(priority)
}

/// Sets the priority of a thread.
#[doc(alias = "SetThreadPriority")]
pub fn set_thread_priority(thread: Handle, priority: u32) -> Result {
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe { svc!("0xD", "x0" = thread.0, "x1" = priority) }
}

/// Returns the preferred core and the affinity mask of a thread.
#[doc(alias = "GetThreadCoreMask")]
pub fn thread_core_mask(thread: Handle) -> Result<(i32, u64)> {
    let core: i32;
    let mask: u64;
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe { svc!("0xE", "x2" = thread.0 => "x1" = core, "x2" = mask) }?;
    Ok((core, mask))
}

/// Sets the preferred core and the affinity mask of a thread.
#[doc(alias = "SetThreadCoreMask")]
pub fn set_thread_core_mask(thread: Handle, preferred_core: i32, mask: u64) -> Result {
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe { svc!("0xF", "x0" = thread.0, "x1" = preferred_core, "x2" = mask) }
}

/// Returns the core that the thread runs on.
#[doc(alias = "GetCurrentProcessorNumber")]
pub fn current_processor_number() -> u32 {
    // SAFETY: the call takes no arguments.
    Error::raw_result(unsafe { svc!("0x10") })
}

/// Signals the writable end of an event.
#[doc(alias = "SignalEvent")]
pub fn signal_event(event: Handle) -> Result {
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe { svc!("0x11", "x0" = event.0) }
}

/// Clears an event.
#[doc(alias = "ClearEvent")]
pub fn clear_event(event: Handle) -> Result {
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe { svc!("0x12", "x0" = event.0) }
}

/// Maps shared memory.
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
    // SAFETY: the caller upholds the contract.
    unsafe {
        svc!(
            "0x13",
            "x0" = memory.0,
            "x1" = address,
            "x2" = size,
            "x3" = permission.bits()
        )
    }
}

/// Unmaps shared memory.
///
/// # Safety
///
/// Nothing may access the mapping any more.
#[doc(alias = "UnmapSharedMemory")]
pub unsafe fn unmap_shared_memory(memory: Handle, address: *mut u8, size: usize) -> Result {
    // SAFETY: the caller upholds the contract.
    unsafe { svc!("0x14", "x0" = memory.0, "x1" = address, "x2" = size) }
}

/// Creates transfer memory from a page-aligned range. The process keeps only `permission` until the handle closes.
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
    let handle: u32;
    // SAFETY: the caller upholds the contract.
    unsafe {
        svc!("0x15", "x1" = address, "x2" = size, "x3" = permission.bits() => "x1" = handle)
    }?;
    Ok(owned(handle))
}

/// Closes a handle.
///
/// # Safety
///
/// No [`OwnedHandle`] may own the handle.
#[doc(alias = "CloseHandle")]
pub unsafe fn close_handle(handle: Handle) -> Result {
    // SAFETY: the caller upholds the contract.
    unsafe { svc!("0x16", "x0" = handle.0) }
}

/// Resets a signalled event or process.
#[doc(alias = "ResetSignal")]
pub fn reset_signal(handle: Handle) -> Result {
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe { svc!("0x17", "x0" = handle.0) }
}

/// Waits for one of up to [`MAX_WAIT_OBJECTS`] handles and returns its index.
///
/// This is the raw call, which `cancel_synchronization` can interrupt.
#[doc(alias = "WaitSynchronization")]
pub fn wait_synchronization(handles: &[Handle], timeout: i64) -> Result<usize> {
    let index: u32;
    // SAFETY: the kernel only reads the handles, and `Handle` has the layout of a handle.
    unsafe {
        svc!("0x18", "x1" = handles.as_ptr(), "x2" = handles.len() as u32, "x3" = timeout => "x1" = index)
    }?;
    Ok(index as usize)
}

/// Waits for one handle. This is the raw call, which `cancel_synchronization` can interrupt.
#[doc(alias = "WaitSynchronizationSingle")]
pub fn wait_synchronization_single(handle: Handle, timeout: i64) -> Result {
    wait_synchronization(&[handle], timeout).map(drop)
}

/// Makes the current or next wait of a thread return early.
#[doc(alias = "CancelSynchronization")]
pub fn cancel_synchronization(thread: Handle) -> Result {
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe { svc!("0x19", "x0" = thread.0) }
}

/// Waits until the owner of a lock hands it over.
#[doc(alias = "ArbitrateLock")]
pub fn arbitrate_lock(owner: Handle, tag: &AtomicU32, own: Handle) -> Result {
    // SAFETY: the kernel only accesses the tag, and does so atomically.
    unsafe { svc!("0x1A", "x0" = owner.0, "x1" = tag.as_ptr(), "x2" = own.0) }
}

/// Hands a lock to the next waiting thread.
#[doc(alias = "ArbitrateUnlock")]
pub fn arbitrate_unlock(tag: &AtomicU32) -> Result {
    // SAFETY: the kernel only accesses the tag, and does so atomically.
    unsafe { svc!("0x1B", "x0" = tag.as_ptr()) }
}

/// Releases a lock and waits on a key.
#[doc(alias = "WaitProcessWideKeyAtomic")]
pub fn wait_process_wide_key(
    tag: &AtomicU32,
    key: &AtomicU32,
    own: Handle,
    timeout: i64,
) -> Result {
    // SAFETY: the kernel only accesses the tag and the key, and does so atomically.
    unsafe {
        svc!(
            "0x1C",
            "x0" = tag.as_ptr(),
            "x1" = key.as_ptr(),
            "x2" = own.0,
            "x3" = timeout
        )
    }
}

/// Wakes threads that wait on a key. A negative count wakes all of them.
#[doc(alias = "SignalProcessWideKey")]
pub fn signal_process_wide_key(key: &AtomicU32, count: i32) {
    // SAFETY: the kernel only accesses the key, and does so atomically.
    let _ = unsafe { svc!("0x1D", "x0" = key.as_ptr(), "x1" = count) };
}

/// Returns the system tick.
#[doc(alias = "GetSystemTick")]
pub fn system_tick() -> i64 {
    let tick: i64;
    // SAFETY: the call takes no arguments.
    unsafe { asm!("svc 0x1E", lateout("x0") tick, clobber_abi("C")) };
    tick
}

/// Returns the address of memory for a descriptor of a message.
#[inline]
pub fn descriptor_address(memory: *const [u8]) -> u64 {
    memory.cast::<u8>().expose_provenance() as u64
}

/// Returns a pointer to the memory at the address in a descriptor of a message.
#[inline]
pub fn descriptor_pointer(address: u64) -> *mut u8 {
    core::ptr::with_exposed_provenance_mut(address as usize)
}

/// Connects to a named port. Names have at most 11 characters.
#[doc(alias = "ConnectToNamedPort")]
pub fn connect_to_named_port(name: &CStr) -> Result<OwnedHandle> {
    let handle: u32;
    // SAFETY: the kernel only reads the string.
    unsafe { svc!("0x1F", "x1" = name.as_ptr() => "x1" = handle) }?;
    Ok(owned(handle))
}

/// Sends a light request and replaces the data with the response.
#[doc(alias = "SendSyncRequestLight")]
pub fn send_sync_request_light(session: Handle, data: &mut [u32; 7]) -> Result {
    let [mut d0, mut d1, mut d2, mut d3, mut d4, mut d5, mut d6] = *data;
    let code: u32;
    // SAFETY: a light request only transfers registers.
    unsafe {
        asm!(
            "svc 0x20",
            inlateout("x0") session.0 => code,
            inlateout("x1") d0,
            inlateout("x2") d1,
            inlateout("x3") d2,
            inlateout("x4") d3,
            inlateout("x5") d4,
            inlateout("x6") d5,
            inlateout("x7") d6,
            clobber_abi("C"),
        );
    }
    Error::check(code)?;
    *data = [d0, d1, d2, d3, d4, d5, d6];
    Ok(())
}

/// Sends the message in thread-local storage and waits for the response.
///
/// # Safety
///
/// The message must be valid, and the memory that its descriptors name must stay valid for the
/// access that they grant.
#[doc(alias = "SendSyncRequest")]
pub unsafe fn send_sync_request(session: Handle) -> Result {
    // SAFETY: the caller upholds the contract.
    unsafe { svc!("0x21", "x0" = session.0) }
}

/// Sends the message in a page-aligned buffer and waits for the response.
///
/// # Safety
///
/// The message must be valid, and the memory that its descriptors name must stay valid for the
/// access that they grant.
#[doc(alias = "SendSyncRequestWithUserBuffer")]
pub unsafe fn send_sync_request_with_user_buffer(buffer: &mut [u8], session: Handle) -> Result {
    // SAFETY: the caller upholds the contract.
    unsafe {
        svc!(
            "0x22",
            "x0" = buffer.as_mut_ptr(),
            "x1" = buffer.len(),
            "x2" = session.0
        )
    }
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
    let handle: u32;
    // SAFETY: the caller upholds the contract.
    unsafe { svc!("0x23", "x1" = buffer, "x2" = size, "x3" = session.0 => "x1" = handle) }?;
    Ok(owned(handle))
}

/// Returns the ID of a process, or of the process that owns a thread.
#[doc(alias = "GetProcessId")]
pub fn process_id(handle: Handle) -> Result<u64> {
    let id: u64;
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe { svc!("0x24", "x1" = handle.0 => "x1" = id) }?;
    Ok(id)
}

/// Returns the ID of a thread.
#[doc(alias = "GetThreadId")]
pub fn thread_id(thread: Handle) -> Result<u64> {
    let id: u64;
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe { svc!("0x25", "x1" = thread.0 => "x1" = id) }?;
    Ok(id)
}

/// Reports a break to the debugger or the crash reporter. The reason is a [`BreakReason`], and
/// [`BreakReason::NOTIFICATION_ONLY_FLAG`] lets the process continue.
#[doc(alias = "Break")]
pub fn break_process(reason: BreakReason, data: &[u8]) -> Result {
    // SAFETY: the kernel and debuggers only read the data.
    unsafe {
        svc!(
            "0x26",
            "x0" = reason.0,
            "x1" = data.as_ptr(),
            "x2" = data.len()
        )
    }
}

/// Sends text to the debugger.
#[doc(alias = "OutputDebugString")]
pub fn output_debug_string(text: &[u8]) -> Result {
    // SAFETY: the kernel only reads the text.
    unsafe { svc!("0x27", "x0" = text.as_ptr(), "x1" = text.len()) }
}

/// Leaves a user-mode exception handler.
///
/// # Safety
///
/// The thread must be handling an exception, and the frame in thread-local storage must be valid.
#[doc(alias = "ReturnFromException")]
pub unsafe fn return_from_exception(result: Result) -> ! {
    // SAFETY: the call does not return, and the caller prepared the exception frame.
    unsafe { asm!("svc 0x28", in("x0") Error::raw_result(result), options(noreturn)) }
}

/// Returns a property of the kernel, a process or a thread.
#[doc(alias = "GetInfo")]
pub fn info(kind: InfoType, handle: Handle, sub_kind: u64) -> Result<u64> {
    let value: u64;
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe { svc!("0x29", "x1" = kind.0, "x2" = handle.0, "x3" = sub_kind => "x1" = value) }?;
    Ok(value)
}

/// Flushes the whole data cache by set and way.
#[doc(alias = "FlushEntireDataCache")]
pub fn flush_entire_data_cache() {
    // SAFETY: flushing does not change the contents of memory.
    let _ = unsafe { svc!("0x2A") };
}

/// Flushes a range from the data cache.
///
/// # Safety
///
/// The caller must own the range.
#[doc(alias = "FlushDataCache")]
pub unsafe fn flush_data_cache(address: *const u8, size: usize) -> Result {
    // SAFETY: the caller upholds the contract.
    unsafe { svc!("0x2B", "x0" = address, "x1" = size) }
}

/// \[3.0.0+\] Maps new heap memory at an address in the alias region.
///
/// # Safety
///
/// The range must be unused address space.
#[doc(alias = "MapPhysicalMemory")]
pub unsafe fn map_physical_memory(address: *mut u8, size: usize) -> Result {
    // SAFETY: the caller upholds the contract.
    unsafe { svc!("0x2C", "x0" = address, "x1" = size) }
}

/// \[3.0.0+\] Undoes [`map_physical_memory`].
///
/// # Safety
///
/// Nothing may access the mapping any more.
#[doc(alias = "UnmapPhysicalMemory")]
pub unsafe fn unmap_physical_memory(address: *mut u8, size: usize) -> Result {
    // SAFETY: the caller upholds the contract.
    unsafe { svc!("0x2D", "x0" = address, "x1" = size) }
}

/// \[5.0.0+\] Returns the context and the ID of a thread that will run in the future.
#[doc(alias = "GetDebugFutureThreadInfo")]
pub fn debug_future_thread_info(
    debug: Handle,
    nanoseconds: i64,
) -> Result<(LastThreadContext, u64)> {
    let (fp, sp, lr, pc, id): (u64, u64, u64, u64, u64);
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe {
        svc!("0x2E", "x2" = debug.0, "x3" = nanoseconds => "x1" = fp, "x2" = sp, "x3" = lr, "x4" = pc, "x5" = id)
    }?;
    Ok((LastThreadContext { fp, sp, lr, pc }, id))
}

/// Returns the context, the thread-local storage address and the flags of the last scheduled thread.
#[doc(alias = "GetLastThreadInfo")]
pub fn last_thread_info() -> Result<(LastThreadContext, u64, LastThreadInfoFlag)> {
    let (fp, sp, lr, pc, tls): (u64, u64, u64, u64, u64);
    let flags: u32;
    // SAFETY: the kernel touches no memory of the caller.
    unsafe {
        svc!("0x2F" => "x1" = fp, "x2" = sp, "x3" = lr, "x4" = pc, "x5" = tls, "x6" = flags)
    }?;
    Ok((
        LastThreadContext { fp, sp, lr, pc },
        tls,
        LastThreadInfoFlag::from_bits_retain(flags),
    ))
}

/// Returns the limit of a resource.
#[doc(alias = "GetResourceLimitLimitValue")]
pub fn resource_limit_limit_value(limit: Handle, resource: LimitableResource) -> Result<i64> {
    let value: i64;
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe { svc!("0x30", "x1" = limit.0, "x2" = resource.0 => "x1" = value) }?;
    Ok(value)
}

/// Returns the current use of a resource.
#[doc(alias = "GetResourceLimitCurrentValue")]
pub fn resource_limit_current_value(limit: Handle, resource: LimitableResource) -> Result<i64> {
    let value: i64;
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe { svc!("0x31", "x1" = limit.0, "x2" = resource.0 => "x1" = value) }?;
    Ok(value)
}

/// Pauses or resumes a thread.
#[doc(alias = "SetThreadActivity")]
pub fn set_thread_activity(thread: Handle, activity: ThreadActivity) -> Result {
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe { svc!("0x32", "x0" = thread.0, "x1" = activity.0) }
}

/// Returns the registers of a paused thread.
#[doc(alias = "GetThreadContext3")]
pub fn thread_context(thread: Handle) -> Result<ThreadContext> {
    let mut context = ThreadContext::default();
    // SAFETY: the kernel writes one `ThreadContext`, for which every bit pattern is valid.
    unsafe { svc!("0x33", "x0" = &raw mut context, "x1" = thread.0) }?;
    Ok(context)
}

/// \[4.0.0+\] Waits on an address, depending on its value.
///
/// Use [`wait_for_address_64`] for [`ArbitrationType::WaitIfEqual64`], which would read past the
/// value here and returns an error.
#[doc(alias = "WaitForAddress")]
pub fn wait_for_address(
    address: &AtomicU32,
    kind: ArbitrationType,
    value: i32,
    timeout: i64,
) -> Result {
    if kind == ArbitrationType::WAIT_IF_EQUAL_64 {
        return Err(svc::INVALID_ENUM_VALUE);
    }
    // SAFETY: the kernel accesses the address atomically, and only its 32 bits.
    unsafe {
        svc!(
            "0x34",
            "x0" = address.as_ptr(),
            "x1" = kind.0,
            "x2" = i64::from(value),
            "x3" = timeout
        )
    }
}

/// \[19.0.0+\] Waits while a 64-bit value is equal to `value`.
#[doc(alias = "WaitForAddress")]
pub fn wait_for_address_64(address: &AtomicU64, value: i64, timeout: i64) -> Result {
    // SAFETY: the kernel accesses the address atomically.
    unsafe {
        svc!(
            "0x34",
            "x0" = address.as_ptr(),
            "x1" = ArbitrationType::WAIT_IF_EQUAL_64.0,
            "x2" = value,
            "x3" = timeout
        )
    }
}

/// \[4.0.0+\] Signals an address and updates its value, depending on `kind`.
#[doc(alias = "SignalToAddress")]
pub fn signal_to_address(address: &AtomicU32, kind: SignalType, value: i32, count: i32) -> Result {
    // SAFETY: the kernel accesses the address atomically.
    unsafe {
        svc!(
            "0x35",
            "x0" = address.as_ptr(),
            "x1" = kind.0,
            "x2" = value,
            "x3" = count
        )
    }
}

/// \[8.0.0+\] Synchronizes the preemption state after a change of the disable count.
#[doc(alias = "SynchronizePreemptionState")]
pub fn synchronize_preemption_state() {
    // SAFETY: the call takes no arguments.
    let _ = unsafe { svc!("0x36") };
}

/// \[11.0.0+\] Returns the peak use of a resource.
#[doc(alias = "GetResourceLimitPeakValue")]
pub fn resource_limit_peak_value(limit: Handle, resource: LimitableResource) -> Result<i64> {
    let value: i64;
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe { svc!("0x37", "x1" = limit.0, "x2" = resource.0 => "x1" = value) }?;
    Ok(value)
}

/// \[13.0.0+\] Creates an I/O pool.
#[doc(alias = "CreateIoPool")]
pub fn create_io_pool(kind: IoPoolType) -> Result<OwnedHandle> {
    let handle: u32;
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe { svc!("0x39", "x1" = kind.0 => "x1" = handle) }?;
    Ok(owned(handle))
}

/// \[13.0.0+\] Creates an I/O region.
#[doc(alias = "CreateIoRegion")]
pub fn create_io_region(
    pool: Handle,
    physical_address: u64,
    size: u64,
    mapping: MemoryMapping,
    permission: MemoryPermission,
) -> Result<OwnedHandle> {
    let handle: u32;
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe {
        svc!("0x3A", "x1" = pool.0, "x2" = physical_address, "x3" = size, "x4" = mapping.0, "x5" = permission.bits() => "x1" = handle)
    }?;
    Ok(owned(handle))
}

/// \[1.0.0-3.0.2\] Makes the kernel log information.
///
/// # Safety
///
/// The operation must not break memory safety.
#[doc(alias = "DumpInfo")]
pub unsafe fn dump_info(kind: u32, argument: u64) {
    // SAFETY: the caller upholds the contract.
    let _ = unsafe { svc!("0x3C", "x0" = kind, "x1" = argument) };
}

/// \[4.0.0+\] Performs a debugging operation on the kernel.
///
/// # Safety
///
/// The operation must not break memory safety.
#[doc(alias = "KernelDebug")]
pub unsafe fn kernel_debug(kind: KernelDebugType, arguments: [u64; 3]) {
    // SAFETY: the caller upholds the contract.
    let _ = unsafe {
        svc!(
            "0x3C",
            "x0" = kind.0,
            "x1" = arguments[0],
            "x2" = arguments[1],
            "x3" = arguments[2]
        )
    };
}

/// \[4.0.0+\] Changes the state of kernel tracing.
#[doc(alias = "ChangeKernelTraceState")]
pub fn change_kernel_trace_state(state: KernelTraceState) {
    // SAFETY: the kernel only passes the value on.
    let _ = unsafe { svc!("0x3D", "x0" = state.0) };
}

/// Creates a session and returns its server and client ends.
#[doc(alias = "CreateSession")]
pub fn create_session(is_light: bool, name: u64) -> Result<(OwnedHandle, OwnedHandle)> {
    let server: u32;
    let client: u32;
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe {
        svc!("0x40", "x2" = u32::from(is_light), "x3" = name => "x1" = server, "x2" = client)
    }?;
    Ok((owned(server), owned(client)))
}

/// Accepts a session on a port.
#[doc(alias = "AcceptSession")]
pub fn accept_session(port: Handle) -> Result<OwnedHandle> {
    let handle: u32;
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe { svc!("0x41", "x1" = port.0 => "x1" = handle) }?;
    Ok(owned(handle))
}

/// Replies to a light request and waits for the next one.
#[doc(alias = "ReplyAndReceiveLight")]
pub fn reply_and_receive_light(session: Handle, data: &mut [u32; 7]) -> Result {
    let [mut d0, mut d1, mut d2, mut d3, mut d4, mut d5, mut d6] = *data;
    let code: u32;
    // SAFETY: a light request only transfers registers.
    unsafe {
        asm!(
            "svc 0x42",
            inlateout("x0") session.0 => code,
            inlateout("x1") d0,
            inlateout("x2") d1,
            inlateout("x3") d2,
            inlateout("x4") d3,
            inlateout("x5") d4,
            inlateout("x6") d5,
            inlateout("x7") d6,
            clobber_abi("C"),
        );
    }
    Error::check(code)?;
    *data = [d0, d1, d2, d3, d4, d5, d6];
    Ok(())
}

/// Replies with the message in thread-local storage, then waits for a request on any handle and
/// returns its index.
///
/// The index is valid even for some errors, such as a closed session.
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
    let index: i32;
    // SAFETY: the kernel only reads the handles. The caller prepared the message.
    let result = unsafe {
        svc!("0x43", "x1" = handles.as_ptr(), "x2" = handles.len() as u32, "x3" = reply_target.0, "x4" = timeout => "x1" = index)
    };
    (result, index)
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
    let index: i32;
    // SAFETY: the kernel only reads the handles. The caller prepared the message.
    let result = unsafe {
        svc!("0x44", "x1" = buffer.as_mut_ptr(), "x2" = buffer.len(), "x3" = handles.as_ptr(), "x4" = handles.len() as u32, "x5" = reply_target.0, "x6" = timeout => "x1" = index)
    };
    (result, index)
}

/// Creates an event and returns its writable and readable ends.
#[doc(alias = "CreateEvent")]
pub fn create_event() -> Result<(OwnedHandle, OwnedHandle)> {
    let writable: u32;
    let readable: u32;
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe { svc!("0x45" => "x1" = writable, "x2" = readable) }?;
    Ok((owned(writable), owned(readable)))
}

/// \[13.0.0+\] Maps an I/O region.
///
/// # Safety
///
/// The destination must be unused address space.
#[doc(alias = "MapIoRegion")]
pub unsafe fn map_io_region(
    region: Handle,
    address: *mut u8,
    size: usize,
    permission: MemoryPermission,
) -> Result {
    // SAFETY: the caller upholds the contract.
    unsafe {
        svc!(
            "0x46",
            "x0" = region.0,
            "x1" = address,
            "x2" = size,
            "x3" = permission.bits()
        )
    }
}

/// \[13.0.0+\] Undoes [`map_io_region`].
///
/// # Safety
///
/// Nothing may access the mapping any more.
#[doc(alias = "UnmapIoRegion")]
pub unsafe fn unmap_io_region(region: Handle, address: *mut u8, size: usize) -> Result {
    // SAFETY: the caller upholds the contract.
    unsafe { svc!("0x47", "x0" = region.0, "x1" = address, "x2" = size) }
}

/// \[5.0.0+\] Maps unsafe memory, which the GPU can access, at an address.
///
/// # Safety
///
/// The destination must be unused address space.
#[doc(alias = "MapPhysicalMemoryUnsafe")]
pub unsafe fn map_physical_memory_unsafe(address: *mut u8, size: usize) -> Result {
    // SAFETY: the caller upholds the contract.
    unsafe { svc!("0x48", "x0" = address, "x1" = size) }
}

/// \[5.0.0+\] Undoes [`map_physical_memory_unsafe`].
///
/// # Safety
///
/// Nothing may access the mapping any more.
#[doc(alias = "UnmapPhysicalMemoryUnsafe")]
pub unsafe fn unmap_physical_memory_unsafe(address: *mut u8, size: usize) -> Result {
    // SAFETY: the caller upholds the contract.
    unsafe { svc!("0x49", "x0" = address, "x1" = size) }
}

/// \[5.0.0+\] Sets the system-wide limit for unsafe memory.
#[doc(alias = "SetUnsafeLimit")]
pub fn set_unsafe_limit(size: u64) -> Result {
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe { svc!("0x4A", "x0" = size) }
}

/// \[4.0.0+\] Creates code memory from a page-aligned range.
///
/// # Safety
///
/// The caller must own the range and must not access it until the handle closes.
#[doc(alias = "CreateCodeMemory")]
pub unsafe fn create_code_memory(address: *mut u8, size: usize) -> Result<OwnedHandle> {
    let handle: u32;
    // SAFETY: the caller upholds the contract.
    unsafe { svc!("0x4B", "x1" = address, "x2" = size => "x1" = handle) }?;
    Ok(owned(handle))
}

/// \[4.0.0+\] Maps or unmaps code memory.
///
/// # Safety
///
/// The address must be unused address space for a map operation, and nothing may access the mapping
/// any more for an unmap operation.
#[doc(alias = "ControlCodeMemory")]
pub unsafe fn control_code_memory(
    memory: Handle,
    operation: CodeMemoryOperation,
    address: *mut u8,
    size: usize,
    permission: MemoryPermission,
) -> Result {
    // SAFETY: the caller upholds the contract.
    unsafe {
        svc!(
            "0x4C",
            "x0" = memory.0,
            "x1" = operation.0,
            "x2" = address,
            "x3" = size,
            "x4" = u64::from(permission.bits())
        )
    }
}

/// Puts the system to sleep.
#[doc(alias = "SleepSystem")]
pub fn sleep_system() {
    // SAFETY: the call takes no arguments.
    let _ = unsafe { svc!("0x4D") };
}

/// Reads and writes a hardware register, and returns its old value.
///
/// # Safety
///
/// The write must not break memory safety, for example through a DMA engine.
#[doc(alias = "ReadWriteRegister")]
pub unsafe fn read_write_register(address: u64, mask: u32, value: u32) -> Result<u32> {
    let old: u32;
    // SAFETY: the caller upholds the contract.
    unsafe { svc!("0x4E", "x1" = address, "x2" = mask, "x3" = value => "x1" = old) }?;
    Ok(old)
}

/// Pauses or resumes a process.
#[doc(alias = "SetProcessActivity")]
pub fn set_process_activity(process: Handle, activity: ProcessActivity) -> Result {
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe { svc!("0x4F", "x0" = process.0, "x1" = activity.0) }
}

/// Creates shared memory.
#[doc(alias = "CreateSharedMemory")]
pub fn create_shared_memory(
    size: usize,
    local: MemoryPermission,
    remote: MemoryPermission,
) -> Result<OwnedHandle> {
    let handle: u32;
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe {
        svc!("0x50", "x1" = size, "x2" = local.bits(), "x3" = remote.bits() => "x1" = handle)
    }?;
    Ok(owned(handle))
}

/// Maps transfer memory.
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
    // SAFETY: the caller upholds the contract.
    unsafe {
        svc!(
            "0x51",
            "x0" = memory.0,
            "x1" = address,
            "x2" = size,
            "x3" = permission.bits()
        )
    }
}

/// Unmaps transfer memory.
///
/// # Safety
///
/// Nothing may access the mapping any more.
#[doc(alias = "UnmapTransferMemory")]
pub unsafe fn unmap_transfer_memory(memory: Handle, address: *mut u8, size: usize) -> Result {
    // SAFETY: the caller upholds the contract.
    unsafe { svc!("0x52", "x0" = memory.0, "x1" = address, "x2" = size) }
}

/// Creates an event for an interrupt.
#[doc(alias = "CreateInterruptEvent")]
pub fn create_interrupt_event(interrupt: i32, kind: InterruptType) -> Result<OwnedHandle> {
    let handle: u32;
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe { svc!("0x53", "x1" = interrupt, "x2" = kind.0 => "x1" = handle) }?;
    Ok(owned(handle))
}

/// Returns the physical mapping of an address.
#[doc(alias = "QueryPhysicalAddress")]
pub fn query_physical_address(address: usize) -> Result<PhysicalMemoryInfo> {
    let (physical_address, virtual_address, size): (u64, u64, u64);
    // SAFETY: the kernel touches no memory of the caller.
    unsafe {
        svc!("0x54", "x1" = address => "x1" = physical_address, "x2" = virtual_address, "x3" = size)
    }?;
    Ok(PhysicalMemoryInfo {
        physical_address,
        virtual_address,
        size,
    })
}

/// \[10.0.0+\] Returns the address and size of the mapping of an I/O range.
#[doc(alias = "QueryMemoryMapping")]
pub fn query_memory_mapping(physical_address: u64, size: u64) -> Result<(u64, u64)> {
    let address: u64;
    let mapped: u64;
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe { svc!("0x55", "x2" = physical_address, "x3" = size => "x1" = address, "x2" = mapped) }?;
    Ok((address, mapped))
}

/// \[1.0.0-9.2.0\] Returns the address of the mapping of an I/O range.
#[doc(alias = "LegacyQueryIoMapping")]
pub fn legacy_query_io_mapping(physical_address: u64, size: u64) -> Result<u64> {
    let address: u64;
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe { svc!("0x55", "x1" = physical_address, "x2" = size => "x1" = address) }?;
    Ok(address)
}

/// Creates an address space for a device.
#[doc(alias = "CreateDeviceAddressSpace")]
pub fn create_device_address_space(address: u64, size: u64) -> Result<OwnedHandle> {
    let handle: u32;
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe { svc!("0x56", "x1" = address, "x2" = size => "x1" = handle) }?;
    Ok(owned(handle))
}

/// Attaches a device to an address space.
///
/// # Safety
///
/// The device can access the memory in the address space without regard for Rust references.
#[doc(alias = "AttachDeviceAddressSpace")]
pub unsafe fn attach_device_address_space(device: DeviceName, space: Handle) -> Result {
    // SAFETY: the caller upholds the contract.
    unsafe { svc!("0x57", "x0" = device.0, "x1" = space.0) }
}

/// Detaches a device from an address space.
#[doc(alias = "DetachDeviceAddressSpace")]
pub fn detach_device_address_space(device: DeviceName, space: Handle) -> Result {
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe { svc!("0x58", "x0" = device.0, "x1" = space.0) }
}

/// Maps memory of a process for a device.
///
/// # Safety
///
/// The device can access the memory in the address space without regard for Rust references.
#[doc(alias = "MapDeviceAddressSpaceByForce")]
pub unsafe fn map_device_address_space_by_force(
    space: Handle,
    process: Handle,
    address: u64,
    size: u64,
    device_address: u64,
    option: MapDeviceAddressSpaceOption,
) -> Result {
    // SAFETY: the caller upholds the contract.
    unsafe {
        svc!(
            "0x59",
            "x0" = space.0,
            "x1" = process.0,
            "x2" = address,
            "x3" = size,
            "x4" = device_address,
            "x5" = option.bits()
        )
    }
}

/// Maps aligned memory of a process for a device.
///
/// # Safety
///
/// The device can access the memory in the address space without regard for Rust references.
#[doc(alias = "MapDeviceAddressSpaceAligned")]
pub unsafe fn map_device_address_space_aligned(
    space: Handle,
    process: Handle,
    address: u64,
    size: u64,
    device_address: u64,
    option: MapDeviceAddressSpaceOption,
) -> Result {
    // SAFETY: the caller upholds the contract.
    unsafe {
        svc!(
            "0x5A",
            "x0" = space.0,
            "x1" = process.0,
            "x2" = address,
            "x3" = size,
            "x4" = device_address,
            "x5" = option.bits()
        )
    }
}

/// \[1.0.0-12.1.0\] Maps memory of a process for a device and returns the mapped size.
///
/// # Safety
///
/// The device can access the memory in the address space without regard for Rust references.
#[doc(alias = "MapDeviceAddressSpace")]
pub unsafe fn map_device_address_space(
    space: Handle,
    process: Handle,
    address: u64,
    size: u64,
    device_address: u64,
    permission: MemoryPermission,
) -> Result<u64> {
    let mapped: u64;
    // SAFETY: the caller upholds the contract.
    unsafe {
        svc!("0x5B", "x1" = space.0, "x2" = process.0, "x3" = address, "x4" = size, "x5" = device_address, "x6" = permission.bits() => "x1" = mapped)
    }?;
    Ok(mapped)
}

/// Unmaps memory of a process from a device.
///
/// # Safety
///
/// The device must not need the mapping any more.
#[doc(alias = "UnmapDeviceAddressSpace")]
pub unsafe fn unmap_device_address_space(
    space: Handle,
    process: Handle,
    address: u64,
    size: u64,
    device_address: u64,
) -> Result {
    // SAFETY: the caller upholds the contract.
    unsafe {
        svc!(
            "0x5C",
            "x0" = space.0,
            "x1" = process.0,
            "x2" = address,
            "x3" = size,
            "x4" = device_address
        )
    }
}

/// Invalidates a range of the data cache of a process.
///
/// # Safety
///
/// Writes in the range that have not reached memory are lost.
#[doc(alias = "InvalidateProcessDataCache")]
pub unsafe fn invalidate_process_data_cache(process: Handle, address: u64, size: u64) -> Result {
    // SAFETY: the caller upholds the contract.
    unsafe { svc!("0x5D", "x0" = process.0, "x1" = address, "x2" = size) }
}

/// Cleans a range of the data cache of a process.
///
/// # Safety
///
/// If the process is this one, the caller must own the range.
#[doc(alias = "StoreProcessDataCache")]
pub unsafe fn store_process_data_cache(process: Handle, address: u64, size: u64) -> Result {
    // SAFETY: the caller upholds the contract.
    unsafe { svc!("0x5E", "x0" = process.0, "x1" = address, "x2" = size) }
}

/// Flushes a range of the data cache of a process.
///
/// # Safety
///
/// If the process is this one, the caller must own the range.
#[doc(alias = "FlushProcessDataCache")]
pub unsafe fn flush_process_data_cache(process: Handle, address: u64, size: u64) -> Result {
    // SAFETY: the caller upholds the contract.
    unsafe { svc!("0x5F", "x0" = process.0, "x1" = address, "x2" = size) }
}

/// Attaches to a running process.
#[doc(alias = "DebugActiveProcess")]
pub fn debug_active_process(process_id: u64) -> Result<OwnedHandle> {
    let handle: u32;
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe { svc!("0x60", "x1" = process_id => "x1" = handle) }?;
    Ok(owned(handle))
}

/// Breaks into a debugged process.
#[doc(alias = "BreakDebugProcess")]
pub fn break_debug_process(debug: Handle) -> Result {
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe { svc!("0x61", "x0" = debug.0) }
}

/// Terminates a debugged process.
#[doc(alias = "TerminateDebugProcess")]
pub fn terminate_debug_process(debug: Handle) -> Result {
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe { svc!("0x62", "x0" = debug.0) }
}

/// Returns the next event of a debugged process.
#[doc(alias = "GetDebugEvent")]
pub fn debug_event(debug: Handle) -> Result<DebugEventInfo> {
    let mut event = DebugEventInfo::default();
    // SAFETY: the kernel writes one `DebugEventInfo`, for which every bit pattern is valid.
    unsafe { svc!("0x63", "x0" = &raw mut event, "x1" = debug.0) }?;
    Ok(event)
}

/// \[3.0.0+\] Continues threads of a debugged process.
#[doc(alias = "ContinueDebugEvent")]
pub fn continue_debug_event(debug: Handle, flags: ContinueFlag, thread_ids: &[u64]) -> Result {
    // SAFETY: the kernel only reads the thread IDs.
    unsafe {
        svc!(
            "0x64",
            "x0" = debug.0,
            "x1" = flags.bits(),
            "x2" = thread_ids.as_ptr(),
            "x3" = thread_ids.len() as u32
        )
    }
}

/// \[1.0.0-2.3.0\] Continues a thread of a debugged process.
#[doc(alias = "LegacyContinueDebugEvent")]
pub fn legacy_continue_debug_event(debug: Handle, flags: u32, thread_id: u64) -> Result {
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe { svc!("0x64", "x0" = debug.0, "x1" = flags, "x2" = thread_id) }
}

/// Fills a list with process IDs and returns the number of processes.
#[doc(alias = "GetProcessList")]
pub fn process_list(ids: &mut [u64]) -> Result<usize> {
    let count: u32;
    // SAFETY: the kernel writes at most as many IDs as the list holds.
    unsafe { svc!("0x65", "x1" = ids.as_mut_ptr(), "x2" = ids.len() as u32 => "x1" = count) }?;
    Ok(count as usize)
}

/// Fills a list with thread IDs of a debugged process and returns the number of threads.
#[doc(alias = "GetThreadList")]
pub fn thread_list(ids: &mut [u64], debug: Handle) -> Result<usize> {
    let count: u32;
    // SAFETY: the kernel writes at most as many IDs as the list holds.
    unsafe {
        svc!("0x66", "x1" = ids.as_mut_ptr(), "x2" = ids.len() as u32, "x3" = debug.0 => "x1" = count)
    }?;
    Ok(count as usize)
}

/// Returns register groups of a debugged thread.
#[doc(alias = "GetDebugThreadContext")]
pub fn debug_thread_context(
    debug: Handle,
    thread_id: u64,
    groups: ThreadContextFlag,
) -> Result<ThreadContext> {
    let mut context = ThreadContext::default();
    // SAFETY: the kernel writes one `ThreadContext`, for which every bit pattern is valid.
    unsafe {
        svc!(
            "0x67",
            "x0" = &raw mut context,
            "x1" = debug.0,
            "x2" = thread_id,
            "x3" = groups.bits()
        )
    }?;
    Ok(context)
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
    // SAFETY: the kernel only reads the context. The caller upholds the rest.
    unsafe {
        svc!(
            "0x68",
            "x0" = debug.0,
            "x1" = thread_id,
            "x2" = core::ptr::from_ref(context),
            "x3" = groups.bits()
        )
    }
}

/// Returns the mapping that contains an address of a debugged process.
#[doc(alias = "QueryDebugProcessMemory")]
pub fn query_debug_process_memory(debug: Handle, address: u64) -> Result<(MemoryInfo, PageInfo)> {
    let mut info = MemoryInfo::default();
    let page_info: u32;
    // SAFETY: the kernel writes one `MemoryInfo`, for which every bit pattern is valid.
    unsafe {
        svc!("0x69", "x0" = &raw mut info, "x2" = debug.0, "x3" = address => "x1" = page_info)
    }?;
    Ok((info, PageInfo { flags: page_info }))
}

/// Reads memory of a debugged process.
#[doc(alias = "ReadDebugProcessMemory")]
pub fn read_debug_process_memory(buffer: &mut [u8], debug: Handle, address: u64) -> Result {
    // SAFETY: the kernel only writes to the buffer.
    unsafe {
        svc!(
            "0x6A",
            "x0" = buffer.as_mut_ptr(),
            "x1" = debug.0,
            "x2" = address,
            "x3" = buffer.len()
        )
    }
}

/// Writes memory of a debugged process.
///
/// # Safety
///
/// If the process is this one, the caller must own the range.
#[doc(alias = "WriteDebugProcessMemory")]
pub unsafe fn write_debug_process_memory(debug: Handle, buffer: &[u8], address: u64) -> Result {
    // SAFETY: the kernel only reads the buffer. The caller upholds the rest.
    unsafe {
        svc!(
            "0x6B",
            "x0" = debug.0,
            "x1" = buffer.as_ptr(),
            "x2" = address,
            "x3" = buffer.len()
        )
    }
}

/// Sets a hardware breakpoint register.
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
    // SAFETY: the caller upholds the contract.
    unsafe { svc!("0x6C", "x0" = which.0, "x1" = flags, "x2" = value) }
}

/// Returns a parameter of a debugged thread as a 64-bit and a 32-bit value.
#[doc(alias = "GetDebugThreadParam")]
pub fn debug_thread_param(
    debug: Handle,
    thread_id: u64,
    parameter: DebugThreadParam,
) -> Result<(u64, u32)> {
    let wide: u64;
    let narrow: u32;
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe {
        svc!("0x6D", "x2" = debug.0, "x3" = thread_id, "x4" = parameter.0 => "x1" = wide, "x2" = narrow)
    }?;
    Ok((wide, narrow))
}

/// \[5.0.0+\] Returns a property of the system.
#[doc(alias = "GetSystemInfo")]
pub fn system_info(kind: SystemInfoType, handle: Handle, sub_kind: u64) -> Result<u64> {
    let value: u64;
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe { svc!("0x6F", "x1" = kind.0, "x2" = handle.0, "x3" = sub_kind => "x1" = value) }?;
    Ok(value)
}

/// Creates a port and returns its server and client ends.
#[doc(alias = "CreatePort")]
pub fn create_port(
    max_sessions: i32,
    is_light: bool,
    name: Option<&CStr>,
) -> Result<(OwnedHandle, OwnedHandle)> {
    let (server, client): (u32, u32);
    let name = name.map_or(core::ptr::null(), CStr::as_ptr);
    // SAFETY: the kernel only uses the name as a value.
    unsafe {
        svc!("0x70", "x2" = max_sessions, "x3" = u32::from(is_light), "x4" = name => "x1" = server, "x2" = client)
    }?;
    Ok((owned(server), owned(client)))
}

/// Creates a named port. A session limit of zero removes it and returns no handle.
#[doc(alias = "ManageNamedPort")]
pub fn manage_named_port(name: &CStr, max_sessions: i32) -> Result<Option<OwnedHandle>> {
    let handle: u32;
    // SAFETY: the kernel only reads the name.
    unsafe { svc!("0x71", "x1" = name.as_ptr(), "x2" = max_sessions => "x1" = handle) }?;
    Ok((max_sessions != 0).then(|| owned(handle)))
}

/// Connects to a port.
#[doc(alias = "ConnectToPort")]
pub fn connect_to_port(port: Handle) -> Result<OwnedHandle> {
    let handle: u32;
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe { svc!("0x72", "x1" = port.0 => "x1" = handle) }?;
    Ok(owned(handle))
}

/// Sets the permission of memory in a process.
///
/// # Safety
///
/// If the process is this one, no live reference may need an access that the permission forbids.
#[doc(alias = "SetProcessMemoryPermission")]
pub unsafe fn set_process_memory_permission(
    process: Handle,
    address: u64,
    size: u64,
    permission: MemoryPermission,
) -> Result {
    // SAFETY: the caller upholds the contract.
    unsafe {
        svc!(
            "0x73",
            "x0" = process.0,
            "x1" = address,
            "x2" = size,
            "x3" = permission.bits()
        )
    }
}

/// Maps memory of another process.
///
/// # Safety
///
/// The destination must be unused address space.
#[doc(alias = "MapProcessMemory")]
pub unsafe fn map_process_memory(
    destination: *mut u8,
    process: Handle,
    source: u64,
    size: u64,
) -> Result {
    // SAFETY: the caller upholds the contract.
    unsafe {
        svc!(
            "0x74",
            "x0" = destination,
            "x1" = process.0,
            "x2" = source,
            "x3" = size
        )
    }
}

/// Undoes [`map_process_memory`].
///
/// # Safety
///
/// Nothing may access the mapping any more.
#[doc(alias = "UnmapProcessMemory")]
pub unsafe fn unmap_process_memory(
    destination: *mut u8,
    process: Handle,
    source: u64,
    size: u64,
) -> Result {
    // SAFETY: the caller upholds the contract.
    unsafe {
        svc!(
            "0x75",
            "x0" = destination,
            "x1" = process.0,
            "x2" = source,
            "x3" = size
        )
    }
}

/// Returns the mapping that contains an address of a process.
#[doc(alias = "QueryProcessMemory")]
pub fn query_process_memory(process: Handle, address: u64) -> Result<(MemoryInfo, PageInfo)> {
    let mut info = MemoryInfo::default();
    let page_info: u32;
    // SAFETY: the kernel writes one `MemoryInfo`, for which every bit pattern is valid.
    unsafe {
        svc!("0x76", "x0" = &raw mut info, "x2" = process.0, "x3" = address => "x1" = page_info)
    }?;
    Ok((info, PageInfo { flags: page_info }))
}

/// Maps normal memory of a process as code and takes away access to the source.
///
/// # Safety
///
/// If the process is this one, the caller must own the source and must not access it until it is
/// unmapped again.
#[doc(alias = "MapProcessCodeMemory")]
pub unsafe fn map_process_code_memory(
    process: Handle,
    destination: u64,
    source: u64,
    size: u64,
) -> Result {
    // SAFETY: the caller upholds the contract.
    unsafe {
        svc!(
            "0x77",
            "x0" = process.0,
            "x1" = destination,
            "x2" = source,
            "x3" = size
        )
    }
}

/// Undoes [`map_process_code_memory`].
///
/// # Safety
///
/// If the process is this one, nothing may access or run the mapping any more.
#[doc(alias = "UnmapProcessCodeMemory")]
pub unsafe fn unmap_process_code_memory(
    process: Handle,
    destination: u64,
    source: u64,
    size: u64,
) -> Result {
    // SAFETY: the caller upholds the contract.
    unsafe {
        svc!(
            "0x78",
            "x0" = process.0,
            "x1" = destination,
            "x2" = source,
            "x3" = size
        )
    }
}

/// Creates a process. The capabilities are kernel capability descriptors.
#[doc(alias = "CreateProcess")]
pub fn create_process(
    parameter: &CreateProcessParameter,
    capabilities: &[u32],
) -> Result<OwnedHandle> {
    let handle: u32;
    // SAFETY: the kernel only reads the parameter and the capabilities.
    unsafe {
        svc!("0x79", "x1" = core::ptr::from_ref(parameter), "x2" = capabilities.as_ptr(), "x3" = capabilities.len() => "x1" = handle)
    }?;
    Ok(owned(handle))
}

/// Starts a new process.
#[doc(alias = "StartProcess")]
pub fn start_process(process: Handle, priority: i32, core: i32, stack_size: u32) -> Result {
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe {
        svc!(
            "0x7A",
            "x0" = process.0,
            "x1" = priority,
            "x2" = core,
            "x3" = stack_size
        )
    }
}

/// Terminates a process.
#[doc(alias = "TerminateProcess")]
pub fn terminate_process(process: Handle) -> Result {
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe { svc!("0x7B", "x0" = process.0) }
}

/// Returns a property of a process, such as its [`ProcessState`].
#[doc(alias = "GetProcessInfo")]
pub fn process_info(process: Handle, kind: ProcessInfoType) -> Result<i64> {
    let value: i64;
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe { svc!("0x7C", "x1" = process.0, "x2" = kind.0 => "x1" = value) }?;
    Ok(value)
}

/// Creates a resource limit.
#[doc(alias = "CreateResourceLimit")]
pub fn create_resource_limit() -> Result<OwnedHandle> {
    let handle: u32;
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe { svc!("0x7D" => "x1" = handle) }?;
    Ok(owned(handle))
}

/// Sets the limit of a resource.
#[doc(alias = "SetResourceLimitLimitValue")]
pub fn set_resource_limit_limit_value(
    limit: Handle,
    resource: LimitableResource,
    value: u64,
) -> Result {
    // SAFETY: the kernel validates the arguments and touches no memory of the caller.
    unsafe { svc!("0x7E", "x0" = limit.0, "x1" = resource.0, "x2" = value) }
}

/// Calls the secure monitor and replaces the registers with its results.
///
/// # Safety
///
/// The monitor function must not break memory safety.
#[doc(alias = "CallSecureMonitor")]
pub unsafe fn call_secure_monitor(arguments: &mut SecureMonitorArguments) {
    let [x0, x1, x2, x3, x4, x5, x6, x7] = &mut arguments.r;
    // SAFETY: the caller upholds the contract of the monitor function.
    unsafe {
        asm!(
            "svc 0x7F",
            inlateout("x0") * x0,
            inlateout("x1") * x1,
            inlateout("x2") * x2,
            inlateout("x3") * x3,
            inlateout("x4") * x4,
            inlateout("x5") * x5,
            inlateout("x6") * x6,
            inlateout("x7") * x7,
            clobber_abi("C"),
        );
    }
}

/// \[15.0.0+\] Maps insecure memory at an address.
///
/// # Safety
///
/// The destination must be unused address space.
#[doc(alias = "MapInsecurePhysicalMemory")]
pub unsafe fn map_insecure_physical_memory(address: *mut u8, size: usize) -> Result {
    // SAFETY: the caller upholds the contract.
    unsafe { svc!("0x90", "x0" = address, "x1" = size) }
}

/// \[15.0.0+\] Undoes [`map_insecure_physical_memory`].
///
/// # Safety
///
/// Nothing may access the mapping any more.
#[doc(alias = "UnmapInsecurePhysicalMemory")]
pub unsafe fn unmap_insecure_physical_memory(address: *mut u8, size: usize) -> Result {
    // SAFETY: the caller upholds the contract.
    unsafe { svc!("0x91", "x0" = address, "x1" = size) }
}
