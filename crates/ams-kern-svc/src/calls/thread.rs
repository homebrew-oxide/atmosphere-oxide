// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Threads.

use core::sync::atomic::Ordering::Relaxed;

use ams_kern::current;
use ams_kern::object::KernelObject;
use ams_kern::process::Process;
use ams_kern::thread::{self, Thread, UserStart};
use ams_kern_arch::cpu;
use ams_kern_arch::user::WriteUser;
use ams_kern_base::slab::KRef;
use ams_kern_base::{sched, thread as control};
use ams_kern_core::address::ProcessAddress;
use ams_kern_core::cpu::{CoreId, NUM_VIRTUAL_CORES, Priority};
use ams_results::{Result, svc};
use ams_svc::aarch64::ThreadContext;
use ams_svc::{
    Address, Handle, IDEAL_CORE_DONT_CARE, IDEAL_CORE_NO_UPDATE, IDEAL_CORE_USE_PROCESS_VALUE,
    ThreadFunc, UserPointerMut, YieldType,
};

use super::activity::{check_own, own_thread};
use super::memory::check_array;
use super::object;
use crate::time;

/// Returns the bit of a virtual core, or `None` if there is no such core.
#[doc(alias = "IsValidVirtualCoreId")]
fn core_bit(core: i32) -> Option<u64> {
    let core = usize::try_from(core).ok()?;
    (core < NUM_VIRTUAL_CORES).then(|| 1 << core)
}

/// Checks that threads of a process can use a virtual core.
pub(super) fn check_core(process: &Process, core: i32) -> Result<usize> {
    let bit = core_bit(core).ok_or(svc::INVALID_CORE_ID)?;
    if process.capabilities().core_mask() & bit == 0 {
        return Err(svc::INVALID_CORE_ID);
    }
    Ok(core as usize)
}

/// Checks that threads of a process can have a priority.
#[doc(alias = "CheckThreadPriority")]
pub(super) fn check_priority(process: &Process, priority: i32) -> Result<Priority> {
    Priority::new(priority)
        .filter(|_| process.capabilities().is_priority_allowed(priority))
        .ok_or(svc::INVALID_PRIORITY)
}

/// Creates a thread, which does not run yet.
#[doc(alias = "CreateThread")]
pub fn create_thread(
    out_handle: &mut Handle,
    entry: ThreadFunc,
    argument: Address,
    stack: Address,
    priority: i32,
    core: i32,
) -> Result {
    let process = current::process();
    let core = match core {
        IDEAL_CORE_USE_PROCESS_VALUE => process.ideal_core(),
        core => core,
    };
    let virtual_core = check_core(&process, core)?;
    let priority = check_priority(&process, priority)?;
    let start = UserStart {
        entry: ProcessAddress::new(entry.0 as u64),
        arguments: [argument.0 as u64, 0],
        stack: ProcessAddress::new(stack.0 as u64),
        priority,
        virtual_core,
    };
    let thread = Thread::create(&process, &start)?;
    let handle = process.add_handle(KernelObject::Thread(thread.clone()))?;
    if let Some(region) = thread.control().user_region() {
        region.thread_handle.store(handle.0, Relaxed);
    }
    *out_handle = handle;
    Ok(())
}

/// Lets a new thread run.
#[doc(alias = "StartThread")]
pub fn start_thread(handle: Handle) -> Result {
    Thread::run(&object(handle)?)
}

/// Ends the current thread.
#[doc(alias = "ExitThread")]
pub fn exit_thread() {
    Thread::exit_current();
}

/// Lets the current thread sleep. A number that is not positive says which other
/// threads can run instead.
#[doc(alias = "SleepThread")]
pub fn sleep_thread(nanoseconds: i64) {
    if nanoseconds > 0 {
        thread::sleep(time::timeout(nanoseconds));
        return;
    }
    let current = control::current();
    let has_no_other = current
        .process()
        .is_some_and(|process| current.status().is_yield_useless(process.status()));
    if !has_no_other {
        sched::lock().yield_current_thread(YieldType(nanoseconds));
    }
}

/// Returns the priority of a thread, which can be better than the one it was given
/// while others wait for it.
#[doc(alias = "GetThreadPriority")]
pub fn get_thread_priority(out_priority: &mut i32, handle: Handle) -> Result {
    let thread: KRef<Thread> = object(handle)?;
    *out_priority = sched::lock().priority(thread.key()).value();
    Ok(())
}

/// Sets the priority of a thread of the process.
#[doc(alias = "SetThreadPriority")]
pub fn set_thread_priority(handle: Handle, priority: i32) -> Result {
    let thread = own_thread(handle)?;
    let priority = check_priority(&current::process(), priority)?;
    sched::lock().set_base_priority(thread.key(), priority);
    Ok(())
}

/// Returns the cores that a thread can use, and the one that it prefers.
#[doc(alias = "GetThreadCoreMask")]
pub fn get_thread_core_mask(out_core: &mut i32, out_affinity: &mut u64, handle: Handle) -> Result {
    let thread: KRef<Thread> = object(handle)?;
    (*out_core, *out_affinity) = sched::lock().core_mask(thread.key());
    Ok(())
}

/// Sets the cores that a thread of the process can use.
#[doc(alias = "SetThreadCoreMask")]
pub fn set_thread_core_mask(handle: Handle, core: i32, affinity: u64) -> Result {
    let thread = own_thread(handle)?;
    let process = current::process();
    if core == IDEAL_CORE_USE_PROCESS_VALUE {
        let core = process.ideal_core();
        return thread.set_core_mask(core, 1 << core);
    }
    if affinity & !process.capabilities().core_mask() != 0 {
        return Err(svc::INVALID_CORE_ID);
    }
    if affinity == 0 {
        return Err(svc::INVALID_COMBINATION);
    }
    match core_bit(core) {
        Some(bit) if affinity & bit == 0 => return Err(svc::INVALID_COMBINATION),
        None if !matches!(core, IDEAL_CORE_NO_UPDATE | IDEAL_CORE_DONT_CARE) => {
            return Err(svc::INVALID_CORE_ID);
        }
        _ => {}
    }
    thread.set_core_mask(core, affinity)
}

#[doc(alias = "GetThreadId")]
pub fn get_thread_id(out_id: &mut u64, handle: Handle) -> Result {
    let thread: KRef<Thread> = object(handle)?;
    *out_id = thread.id();
    Ok(())
}

/// Returns the registers of another thread, which the process must have paused.
#[doc(alias = "GetThreadContext3")]
pub fn get_thread_context3(out_context: UserPointerMut<ThreadContext>, handle: Handle) -> Result {
    let thread: KRef<Thread> = object(handle)?;
    check_array(out_context.address(), 1, size_of::<ThreadContext>())?;
    check_own(&thread)?;
    if thread.is(&current::thread()) {
        return Err(svc::BUSY);
    }
    let mut context = ThreadContext::default();
    thread.paused_context(&mut context)?;
    out_context.write(&context)
}

/// Returns the virtual core on which the thread runs.
#[doc(alias = "GetCurrentProcessorNumber")]
pub fn get_current_processor_number() -> i32 {
    let key = control::current().key();
    loop {
        let (core, affinity) = {
            let scheduler = sched::lock();
            (cpu::current_core(), scheduler.core_mask(key).1)
        };
        if affinity & 1 << core.index() != 0 {
            return core.index() as i32;
        }
        let has_core = |&virtual_core: &usize| {
            affinity & 1 << virtual_core != 0 && CoreId::from_virtual(virtual_core) == Some(core)
        };
        if let Some(core) = (0..NUM_VIRTUAL_CORES).find(has_core) {
            return core as i32;
        }
        // The thread is about to move to another core.
    }
}
