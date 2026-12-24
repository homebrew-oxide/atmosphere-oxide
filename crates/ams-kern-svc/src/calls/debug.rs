// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Debuggers.

use ams_kern::current;
use ams_kern::debug::{self, Debug};
use ams_kern::kernel::{self, Settings};
use ams_kern::object::KernelObject;
use ams_kern::process::Process;
use ams_kern::thread::{self, Thread};
use ams_kern_arch::user::{ReadUser, WriteUser};
use ams_kern_base::sched;
use ams_kern_base::slab::KRef;
use ams_kern_core::address::ProcessAddress;
use ams_kern_core::capabilities::DebugPermission;
use ams_kern_core::scheduler::{RunState, Suspension};
use ams_results::{Result, svc};
use ams_svc::aarch64::ThreadContext;
use ams_svc::{
    Address, BreakReason, ContinueFlag, DebugInfo, DebugThreadParam, Handle,
    HardwareBreakPointRegisterName, LastThreadInfoFlag, Size, ThreadContextFlag, ThreadState,
    ThreadSuspend, UserPointer, UserPointerMut, ilp32, lp64,
};
use bytemuck::NoUninit;

use super::memory::{check_array, ensure};
use super::object;
use super::process::{check_list, write_list};
use crate::time;

/// Changes to other processes are only possible in debug mode.
fn check_can_change() -> Result {
    if kernel::settings().contains(Settings::DEBUG_MODE) {
        Ok(())
    } else {
        Err(svc::NOT_IMPLEMENTED)
    }
}

/// Returns whether the process can look at others on consoles without debug mode.
fn is_production_debugger() -> bool {
    current::process().capabilities().debug() == DebugPermission::ForceProduction
}

pub(super) fn check_can_look() -> Result {
    if is_production_debugger() {
        return Ok(());
    }
    check_can_change()
}

/// Stops the current process, unless this is only a notification and nobody
/// debugs it.
#[doc(alias = "Break")]
pub fn break_(reason: BreakReason, address: Address, size: Size) {
    debug::user_break(reason, address.0 as u64, size.0 as u64);
}

/// Becomes the debugger of a process.
#[doc(alias = "DebugActiveProcess")]
pub fn debug_active_process(out_handle: &mut Handle, process_id: u64) -> Result {
    check_can_look()?;
    let process = Process::from_id(process_id).ok_or(svc::INVALID_PROCESS_ID)?;
    let current = current::process();
    let is_allowed = process.capabilities().debug() == DebugPermission::Allow
        || matches!(
            current.capabilities().debug(),
            DebugPermission::Force | DebugPermission::ForceProduction
        );
    if !is_allowed || process.is(&current) {
        return Err(svc::INVALID_STATE);
    }
    let debug = Debug::attach(&process)?;
    *out_handle = current.add_handle(KernelObject::Debug(debug))?;
    Ok(())
}

/// Stops all threads of the process.
#[doc(alias = "BreakDebugProcess")]
pub fn break_debug_process(debug: Handle) -> Result {
    check_can_change()?;
    let debug: KRef<Debug> = object(debug)?;
    debug.stop_process()
}

#[doc(alias = "TerminateDebugProcess")]
pub fn terminate_debug_process(debug: Handle) -> Result {
    check_can_change()?;
    let debug: KRef<Debug> = object(debug)?;
    debug.terminate_process();
    Ok(())
}

/// An event for one of the ABIs.
pub trait EventInfo: NoUninit {
    fn new(flags: u32, thread_id: u64, info: DebugInfo) -> Self;
}

impl EventInfo for lp64::DebugEventInfo {
    fn new(flags: u32, thread_id: u64, info: DebugInfo) -> Self {
        Self::new(flags, thread_id, info)
    }
}

impl EventInfo for ilp32::DebugEventInfo {
    fn new(flags: u32, thread_id: u64, info: DebugInfo) -> Self {
        Self::new(flags, thread_id, info)
    }
}

/// Returns the next event.
#[doc(alias = "GetDebugEvent")]
pub fn get_debug_event<T: EventInfo>(out_info: UserPointerMut<T>, debug: Handle) -> Result {
    check_can_look()?;
    check_array(out_info.address(), 1, size_of::<T>())?;
    let debug: KRef<Debug> = object(debug)?;
    let event = debug.next_event()?;
    out_info.write(&T::new(event.flags.bits(), event.thread_id, event.info))
}

/// The most threads that a debugger can name at once.
const MAX_THREADS: usize = 0x60;

fn continue_flags(flags: u32) -> Result<ContinueFlag> {
    let both = ContinueFlag::CONTINUE_ALL | ContinueFlag::CONTINUE_OTHERS;
    ContinueFlag::from_bits(flags)
        .filter(|flags| !flags.contains(both))
        .ok_or(svc::INVALID_ENUM_VALUE)
}

/// Lets the process continue after an event.
#[doc(alias = "ContinueDebugEvent")]
pub fn continue_debug_event(
    debug: Handle,
    flags: u32,
    thread_ids: UserPointer<u64>,
    count: i32,
) -> Result {
    check_can_change()?;
    let flags = continue_flags(flags)?;
    let count = usize::try_from(count)
        .ok()
        .filter(|&count| count <= MAX_THREADS)
        .ok_or(svc::OUT_OF_RANGE)?;
    let mut copy = [0; MAX_THREADS];
    let copy = &mut copy[..count];
    if count > 0 {
        check_array(thread_ids.address(), count, size_of::<u64>())?;
        thread_ids.read_slice(copy)?;
    }
    let debug: KRef<Debug> = object(debug)?;
    debug.continue_process(flags, copy)
}

/// The same for consoles before 3.0.0, where a debugger always names one thread.
#[doc(alias = "LegacyContinueDebugEvent")]
pub fn legacy_continue_debug_event(debug: Handle, flags: u32, thread_id: u64) -> Result {
    check_can_change()?;
    let flags = continue_flags(flags)?;
    let debug: KRef<Debug> = object(debug)?;
    debug.continue_process(flags, &[thread_id])
}

/// Returns the identifiers of the threads of a process. Without a process these are
/// all threads.
#[doc(alias = "GetThreadList")]
pub fn get_thread_list(
    out_count: &mut i32,
    out_ids: UserPointerMut<u64>,
    max_count: i32,
    handle: Handle,
) -> Result {
    check_can_change()?;
    let max_count = check_list(out_ids, max_count)?;
    let current = current::process();
    let process = if let Ok(debug) = object::<KRef<Debug>>(handle) {
        debug.process().clone()
    } else if is_production_debugger() {
        return Err(svc::INVALID_HANDLE);
    } else if let Ok(process) = current.get_without_pseudo_handle(handle) {
        process
    } else if handle == Handle::INVALID {
        *out_count = write_list::<Thread>(out_ids, max_count, |thread| thread.id())?;
        return Ok(());
    } else {
        return Err(svc::INVALID_HANDLE);
    };
    let mut count = 0;
    process.for_each_thread_id(|id| {
        if count < max_count {
            out_ids.write_at(count, &id)?;
        }
        count += 1;
        Ok(())
    })?;
    *out_count = count as i32;
    Ok(())
}

/// Returns registers of a stopped thread.
#[doc(alias = "GetDebugThreadContext")]
pub fn get_debug_thread_context(
    out_context: UserPointerMut<ThreadContext>,
    debug: Handle,
    thread_id: u64,
    parts: u32,
) -> Result {
    check_can_look()?;
    check_array(out_context.address(), 1, size_of::<ThreadContext>())?;
    let parts = ThreadContextFlag::from_bits(parts)
        .filter(|&parts| ThreadContextFlag::ALL.contains(parts))
        .ok_or(svc::INVALID_ENUM_VALUE)?;
    let debug: KRef<Debug> = object(debug)?;
    let mut context = ThreadContext::default();
    debug.thread_context(thread_id, parts, &mut context)?;
    out_context.write(&context)
}

/// Changes registers of a stopped thread, or lets it make single steps.
#[doc(alias = "SetDebugThreadContext")]
pub fn set_debug_thread_context(
    debug: Handle,
    thread_id: u64,
    context: UserPointer<ThreadContext>,
    parts: u32,
) -> Result {
    let step_parts = ThreadContextFlag::SET_SINGLE_STEP | ThreadContextFlag::CLEAR_SINGLE_STEP;
    check_can_change()?;
    check_array(context.address(), 1, size_of::<ThreadContext>())?;
    let parts = ThreadContextFlag::from_bits(parts)
        .filter(|parts| !parts.contains(step_parts))
        .ok_or(svc::INVALID_ENUM_VALUE)?;
    let context = context.read()?;
    let debug: KRef<Debug> = object(debug)?;
    debug.set_thread_context(thread_id, &context, parts)
}

/// Checks a range of a debugged process and one of the current process.
fn check_ranges(address: Address, buffer: Address, size: Size) -> Result {
    ensure(size.0 > 0, svc::INVALID_SIZE)?;
    let is_valid = |start: Address| start.0.checked_add(size.0).is_some();
    let are_valid = is_valid(address) && is_valid(buffer);
    ensure(are_valid, svc::INVALID_CURRENT_MEMORY)
}

const fn process_address(address: Address) -> ProcessAddress {
    ProcessAddress::new(address.0 as u64)
}

/// Copies memory of a debugged process to a buffer.
#[doc(alias = "ReadDebugProcessMemory")]
pub fn read_debug_process_memory(
    buffer: Address,
    debug: Handle,
    address: Address,
    size: Size,
) -> Result {
    check_can_look()?;
    check_ranges(address, buffer, size)?;
    let debug: KRef<Debug> = object(debug)?;
    debug.read_memory(process_address(buffer), process_address(address), size.0)
}

/// Copies a buffer to memory of a debugged process, even if that is read-only.
#[doc(alias = "WriteDebugProcessMemory")]
pub fn write_debug_process_memory(
    debug: Handle,
    buffer: Address,
    address: Address,
    size: Size,
) -> Result {
    check_can_change()?;
    check_ranges(address, buffer, size)?;
    let debug: KRef<Debug> = object(debug)?;
    debug.write_memory(process_address(address), process_address(buffer), size.0)
}

/// Sets a break point or a watch point, or removes it.
#[doc(alias = "SetHardwareBreakPoint")]
pub fn set_hardware_break_point(
    name: HardwareBreakPointRegisterName,
    flags: u64,
    value: u64,
) -> Result {
    check_can_change()?;
    debug::set_hardware_break_point(name, flags, value)
}

/// Returns something about a thread, which does not have to be stopped.
#[doc(alias = "GetDebugThreadParam")]
pub fn get_debug_thread_param(
    out_64: &mut u64,
    out_32: &mut u32,
    debug: Handle,
    thread_id: u64,
    which: DebugThreadParam,
) -> Result {
    check_can_look()?;
    let debug: KRef<Debug> = object(debug)?;
    let thread = Thread::from_id(thread_id).ok_or(svc::INVALID_THREAD_ID)?;
    if !thread
        .process()
        .is_some_and(|process| process.is(debug.process()))
    {
        return Err(svc::INVALID_THREAD_ID);
    }
    let key = thread.key();
    let scheduler = sched::lock();
    match which {
        DebugThreadParam::PRIORITY => *out_32 = scheduler.priority(key).value() as u32,
        DebugThreadParam::STATE => {
            let mut suspend = ThreadSuspend::empty();
            suspend.set(
                ThreadSuspend::USER,
                scheduler.is_suspend_requested(key, Suspension::THREAD),
            );
            suspend.set(
                ThreadSuspend::DEBUG,
                scheduler.is_suspend_requested(key, Suspension::DEBUG),
            );
            *out_32 = suspend.bits();
            let state = match scheduler.state(key) {
                RunState::Initialized => ThreadState::INITIALIZING,
                RunState::Waiting => ThreadState::WAITING,
                RunState::Runnable => ThreadState::RUNNING,
                RunState::Terminated => ThreadState::TERMINATED,
            };
            *out_64 = state.0.into();
        }
        DebugThreadParam::IDEAL_CORE => {
            let (ideal, _) = scheduler.physical_core_mask(key);
            *out_32 = ideal.map_or(-1, |core| core.index() as i32) as u32;
        }
        DebugThreadParam::CURRENT_CORE => {
            *out_32 = thread.control().status().current_core().index() as u32;
        }
        DebugThreadParam::AFFINITY_MASK => {
            let (_, affinity) = scheduler.physical_core_mask(key);
            *out_32 = affinity.bits() as u32;
        }
        DebugThreadParam::UNKNOWN5 => *out_32 = thread.is_main().into(),
        _ => return Err(svc::INVALID_ENUM_VALUE),
    }
    Ok(())
}

/// The registers of a thread for one of the ABIs.
pub trait LastContext {
    fn new(context: lp64::LastThreadContext) -> Self;
}

impl LastContext for lp64::LastThreadContext {
    fn new(context: lp64::LastThreadContext) -> Self {
        context
    }
}

impl LastContext for ilp32::LastThreadContext {
    fn new(context: lp64::LastThreadContext) -> Self {
        Self {
            fp: context.fp as u32,
            sp: context.sp as u32,
            lr: context.lr as u32,
            pc: context.pc as u32,
        }
    }
}

/// Waits together with the other threads of the process that profile something.
#[doc(alias = "SynchronizeCurrentProcessToFutureTime")]
fn synchronize_process(nanoseconds: i64) -> Result {
    let process = current::process();
    // However the wait ends, this is a success.
    let _ = sched::lock().synchronize_process(process.key(), time::timeout(nanoseconds))?;
    Ok(())
}

/// Waits, and returns where the process of a debugger was then on the same core.
#[doc(alias = "GetDebugFutureThreadInfo")]
pub fn get_debug_future_thread_info<T: LastContext>(
    out_context: &mut T,
    out_thread_id: &mut u64,
    debug: Handle,
    nanoseconds: i64,
) -> Result {
    if !kernel::settings().contains(Settings::DEBUG_MODE) {
        return Err(svc::NO_THREAD);
    }
    let debug: KRef<Debug> = object(debug)?;
    synchronize_process(nanoseconds)?;
    let (context, thread_id) = debug.interrupted_thread()?;
    *out_context = T::new(context);
    *out_thread_id = thread_id;
    Ok(())
}

/// Returns where the current core was before the current thread.
fn last_thread_info<T: LastContext>(
    out_context: &mut T,
    out_local_region: &mut Address,
    out_flags: &mut u32,
) -> Result {
    let last = thread::last_thread()?;
    *out_context = T::new(last.context);
    *out_local_region = Address(last.local_region.get() as usize);
    let mut flags = LastThreadInfoFlag::empty();
    flags.set(LastThreadInfoFlag::THREAD_IN_SYSTEM_CALL, last.is_in_call);
    *out_flags = flags.bits();
    Ok(())
}

/// Returns where the current core was before the current thread, if that was in
/// the same process.
#[doc(alias = "GetLastThreadInfo")]
pub fn get_last_thread_info<T: LastContext>(
    out_context: &mut T,
    out_local_region: &mut Address,
    out_flags: &mut u32,
) -> Result {
    if !kernel::settings().contains(Settings::DEBUG_MODE) {
        return Err(svc::NO_THREAD);
    }
    last_thread_info(out_context, out_local_region, out_flags)
}

/// Waits, and does what [`get_last_thread_info`] does then. Firmware before 6.0.0
/// has this instead of [`get_debug_future_thread_info`].
#[doc(alias = "LegacyGetFutureThreadInfo")]
pub fn legacy_get_future_thread_info<T: LastContext>(
    out_context: &mut T,
    out_local_region: &mut Address,
    out_flags: &mut u32,
    nanoseconds: i64,
) -> Result {
    if !kernel::settings().contains(Settings::DEBUG_MODE) {
        return Err(svc::NO_THREAD);
    }
    synchronize_process(nanoseconds)?;
    last_thread_info(out_context, out_local_region, out_flags)
}
