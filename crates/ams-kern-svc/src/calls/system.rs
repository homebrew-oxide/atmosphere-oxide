// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Calls for the whole system, and the ones around exceptions.

use ams_kern::{dump, exception, log, sleep};
use ams_kern_arch::timer;
use ams_kern_base::{cache, secure_monitor};
use ams_kern_core::address::{PhysicalAddress, ProcessAddress};
use ams_results::{Result, svc};
use ams_svc::{Address, KernelDebugType, KernelTraceState, Size, Tick, UserPointer};
use ams_util::TimeSpan;

use super::memory::check_array;

/// Lets a process continue after an exception that it has handled.
#[doc(alias = "ReturnFromException")]
pub fn return_from_exception(result: Result) {
    exception::return_from_exception(result);
}

/// Returns the time since the console started.
#[doc(alias = "GetSystemTick")]
pub fn get_system_tick() -> i64 {
    timer::tick()
}

/// Turns the console off, and returns when something has woken it up.
#[doc(alias = "SleepSystem")]
pub fn sleep_system() {
    sleep::sleep_system();
}

/// Changes a register of the memory controller or the power management and returns
/// its value.
#[doc(alias = "ReadWriteRegister")]
pub fn read_write_register(
    out_value: &mut u32,
    address: ams_svc::PhysicalAddress,
    mask: u32,
    value: u32,
) -> Result {
    let address = PhysicalAddress::new(address);
    *out_value = secure_monitor::access_register_for_user(address, mask, value)?;
    Ok(())
}

/// Takes a text for a debugger. Only a kernel with debug assertions prints it, the
/// others just check it.
#[doc(alias = "OutputDebugString")]
pub fn output_debug_string(text: UserPointer<u8>, size: Size) -> Result {
    if size.0 == 0 {
        return Ok(());
    }
    check_array(text.address(), size.0, 1)?;
    log::print_user(text, size.0)
}

/// Prints something about the kernel, if it is built with debug assertions.
#[doc(alias = "KernelDebug")]
pub fn kernel_debug(kind: KernelDebugType, argument: u64, _: u64, _: u64) {
    dump::print(kind, argument);
}

/// Starts or stops the trace of the kernel, which it does not have.
#[doc(alias = "ChangeKernelTraceState")]
pub fn change_kernel_trace_state(_state: KernelTraceState) {}

/// Writes all data in the caches of the cores back to memory.
#[doc(alias = "FlushEntireDataCache")]
pub fn flush_entire_data_cache() {
    // This is expensive for everyone, so nobody can do it all the time.
    let end = timer::tick() + Tick::from(TimeSpan::from_millis(1)).0;
    cache::flush_all();
    while timer::tick() < end {
        core::hint::spin_loop();
    }
}

/// Writes data of the process in the caches back to memory.
#[doc(alias = "FlushDataCache")]
pub fn flush_data_cache(address: Address, size: Size) -> Result {
    if size.0 == 0 {
        return Ok(());
    }
    check_array(address.0, size.0, 1).map_err(|_| svc::INVALID_CURRENT_MEMORY)?;
    let address = ProcessAddress::new(address.0 as u64);
    cache::flush_process(address, size.0).map_err(|_| svc::INVALID_CURRENT_MEMORY)
}
