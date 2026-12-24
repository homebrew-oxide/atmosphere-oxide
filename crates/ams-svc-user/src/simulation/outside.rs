// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the calls do outside of a simulation. Waits poll, and may end for no reason where the
//! callers of the kernel have to check again anyway.

use core::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use ams_results::{Result, svc};
use ams_svc::{Handle, InfoType, SignalType};

/// Threads have handles from here on. Those of a simulation are smaller.
pub const FIRST_HANDLE: u32 = 0x2000_0000;

pub const NO_KERNEL: &str = "this call needs a simulation";
pub const NO_LIGHT_SESSIONS: &str = "light sessions are not simulated";

pub fn unsupported() -> Result {
    panic!("{NO_KERNEL}")
}

/// Returns whether a thread outside of a simulation owns a lock.
///
/// It runs at the same time and unlocks without a call to the simulated kernel. So nothing would
/// wake a simulated thread that sleeps until then.
pub fn owns(tag: u32) -> bool {
    tag & FIRST_HANDLE != 0
}

pub fn now() -> i64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_nanos() as i64
}

pub fn sleep(nanoseconds: i64) {
    match u64::try_from(nanoseconds) {
        Ok(nanoseconds) if nanoseconds > 0 => {
            std::thread::sleep(Duration::from_nanos(nanoseconds));
        }
        _ => std::thread::yield_now(),
    }
}

/// Gives other threads the lock for a moment. Without a timeout this looks like a signal.
pub fn wait_for_key(tag: &AtomicU32, own: Handle, timeout: i64) -> Result {
    tag.store(0, SeqCst);
    if timeout >= 0 {
        std::thread::sleep(Duration::from_nanos((timeout as u64).min(1_000_000)));
        if timeout <= 1_000_000 {
            return Err(svc::TIMED_OUT);
        }
    }
    while tag.compare_exchange(0, own.0, SeqCst, SeqCst).is_err() {
        std::thread::yield_now();
    }
    Ok(())
}

pub fn poll_address(should_wait: impl Fn() -> bool, timeout: i64) -> Result {
    let start = now();
    while should_wait() {
        if timeout >= 0 && now() - start >= timeout {
            return Err(svc::TIMED_OUT);
        }
        std::thread::yield_now();
    }
    Err(svc::INVALID_STATE)
}

/// Changes the value as if nobody waited. Threads that poll notice the new value.
pub fn signal_address(address: &AtomicU32, kind: SignalType, expected: i32) -> Result {
    if kind == SignalType::SIGNAL {
        return Ok(());
    }
    let (old, new) = (expected.cast_unsigned(), (expected + 1).cast_unsigned());
    let changed = address.compare_exchange(old, new, SeqCst, SeqCst);
    changed.map(|_| ()).map_err(|_| svc::INVALID_STATE)
}

pub fn info(kind: InfoType, sub_kind: u64) -> Result<u64> {
    match kind {
        InfoType::CORE_MASK => Ok(0b111),
        InfoType::PRIORITY_MASK => Ok(u64::MAX),
        InfoType::IS_SVC_PERMITTED | InfoType::IS_APPLICATION => Ok(1),
        InfoType::DEBUGGER_ATTACHED => Ok(0),
        InfoType::PROGRAM_ID => Ok(0x0100_0000_0000_0000),
        // Any numbers do, as long as they are always the same.
        InfoType::RANDOM_ENTROPY if sub_kind < 4 => {
            Ok((sub_kind + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15))
        }
        _ => Err(svc::INVALID_ENUM_VALUE),
    }
}
