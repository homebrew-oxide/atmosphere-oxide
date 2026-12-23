// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Locks, condition variables and waiting for values in memory.

use ams_kern::{address, current};
use ams_kern_core::address::ProcessAddress;
use ams_results::{Result, svc};
use ams_svc::{Address, ArbitrationType, Handle, SignalType};

use crate::time;

/// The addresses that the kernel uses itself.
#[doc(alias = "KernelVirtualAddressSpaceBase")]
#[doc(alias = "KernelVirtualAddressSpaceEnd")]
const KERNEL_SPACE: core::ops::Range<u64> = 0xFFFF_FF80_0000_0000..0xFFFF_FFFF_FFE0_0000;

/// Returns whether threads can use an address together. Whether there is memory
/// only shows with the first access.
#[doc(alias = "IsValidAddress")]
fn is_valid(address: Address) -> bool {
    let address = address.0 as u64;
    if KERNEL_SPACE.contains(&address) {
        return false;
    }
    let process = current::process();
    let address = ProcessAddress::new(address);
    !process.page_table().is_in_shadow_stack_region(address, 1)
}

/// Waits for a lock that another thread owns, whose handle the lock contains.
#[doc(alias = "ArbitrateLock")]
pub fn arbitrate_lock(owner: Handle, address: Address, tag: u32) -> Result {
    if !is_valid(address) {
        return Err(svc::INVALID_CURRENT_MEMORY);
    }
    if !address.0.is_multiple_of(size_of::<u32>()) {
        return Err(svc::INVALID_ADDRESS);
    }
    address::lock(owner, address.0 as u64, tag)
}

/// Gives a lock to the next thread that waits for it.
#[doc(alias = "ArbitrateUnlock")]
pub fn arbitrate_unlock(address: Address) -> Result {
    if !is_valid(address) {
        return Err(svc::INVALID_CURRENT_MEMORY);
    }
    if !address.0.is_multiple_of(size_of::<u32>()) {
        return Err(svc::INVALID_ADDRESS);
    }
    address::unlock(address.0 as u64)
}

fn condition_variable(key: Address) -> u64 {
    key.0 as u64 & !(size_of::<u32>() as u64 - 1)
}

/// Releases a lock and waits for a condition variable.
#[doc(alias = "WaitProcessWideKeyAtomic")]
pub fn wait_process_wide_key_atomic(
    lock: Address,
    key: Address,
    tag: u32,
    nanoseconds: i64,
) -> Result {
    if !is_valid(lock) {
        return Err(svc::INVALID_POINTER);
    }
    if !lock.0.is_multiple_of(size_of::<u32>()) {
        return Err(svc::INVALID_ADDRESS);
    }
    let timeout = time::timeout(nanoseconds);
    address::wait_condition_variable(lock.0 as u64, condition_variable(key), tag, timeout)
}

/// Wakes threads that wait for a condition variable.
#[doc(alias = "SignalProcessWideKey")]
pub fn signal_process_wide_key(key: Address, count: i32) {
    address::signal_condition_variable(condition_variable(key), count);
}

/// Waits until another thread signals an address, if its value is as described.
#[doc(alias = "WaitForAddress")]
pub fn wait_for_address(
    address: Address,
    kind: ArbitrationType,
    value: i64,
    nanoseconds: i64,
) -> Result {
    if !is_valid(address) {
        return Err(svc::INVALID_CURRENT_MEMORY);
    }
    let size = if kind == ArbitrationType::WAIT_IF_EQUAL_64 {
        size_of::<i64>()
    } else {
        size_of::<i32>()
    };
    if !address.0.is_multiple_of(size) {
        return Err(svc::INVALID_ADDRESS);
    }
    if !matches!(
        kind,
        ArbitrationType::WAIT_IF_LESS_THAN
            | ArbitrationType::DECREMENT_AND_WAIT_IF_LESS_THAN
            | ArbitrationType::WAIT_IF_EQUAL
            | ArbitrationType::WAIT_IF_EQUAL_64
    ) {
        return Err(svc::INVALID_ENUM_VALUE);
    }
    address::wait(address.0 as u64, kind, value, time::timeout(nanoseconds))
}

/// Wakes threads that wait for an address.
#[doc(alias = "SignalToAddress")]
pub fn signal_to_address(address: Address, kind: SignalType, value: i32, count: i32) -> Result {
    if !is_valid(address) {
        return Err(svc::INVALID_CURRENT_MEMORY);
    }
    if !address.0.is_multiple_of(size_of::<i32>()) {
        return Err(svc::INVALID_ADDRESS);
    }
    if !matches!(
        kind,
        SignalType::SIGNAL
            | SignalType::SIGNAL_AND_INCREMENT_IF_EQUAL
            | SignalType::SIGNAL_AND_MODIFY_BY_WAITING_COUNT_IF_EQUAL
    ) {
        return Err(svc::INVALID_ENUM_VALUE);
    }
    address::signal(address.0 as u64, kind, value, count)
}
