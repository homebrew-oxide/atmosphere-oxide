// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Supervisor calls from user mode.
//!
//! On Horizon this has every call, with the types of [`ams_svc`]. Everywhere
//! else, [`simulation`] implements the calls for threads, synchronization and
//! memory of the own process, so that code on top of them can run in host
//! tests. The names and the signatures are the same.
//!
//! Timeouts are in nanoseconds, and negative ones never end.

#![no_std]
#![allow(unsafe_code)]

#[cfg(not(target_os = "horizon"))]
extern crate std;

mod handle;
#[cfg(target_os = "horizon")]
mod horizon;
#[cfg(not(target_os = "horizon"))]
pub mod simulation;

use core::sync::atomic::Ordering::Relaxed;

pub use ams_results::{Error, Result};
pub use ams_svc::lp64::{
    DebugEventInfo, LastThreadContext, PhysicalMemoryInfo, SecureMonitorArguments,
};
pub use ams_svc::*;
pub use handle::OwnedHandle;
#[cfg(target_os = "horizon")]
pub use horizon::*;
#[cfg(not(target_os = "horizon"))]
pub use simulation::calls::*;

/// The most objects that a thread can wait on at once.
pub const MAX_WAIT_OBJECTS: usize = ARGUMENT_HANDLE_COUNT_MAX as usize;

/// Where user mode keeps the handle of a thread in [`ThreadLocalRegion::user`]. The layout is shared
/// with other homebrew.
pub const THREAD_HANDLE_WORD: usize = (0x1E4 - core::mem::offset_of!(ThreadLocalRegion, user)) / 4;

/// Runs `f` with the thread-local region of the current thread.
#[inline]
pub fn with_thread_local_region<R>(f: impl FnOnce(&ThreadLocalRegion) -> R) -> R {
    #[cfg(target_os = "horizon")]
    let region = ams_svc::thread_local_region();
    #[cfg(not(target_os = "horizon"))]
    let region = simulation::thread_local_region();
    // SAFETY: The region stays valid while the thread runs, and every field is atomic.
    f(unsafe { &*region })
}

/// Returns the handle of the current thread, which locks use as their tag.
#[inline]
pub fn current_thread_handle() -> Handle {
    with_thread_local_region(|region| Handle(region.user[THREAD_HANDLE_WORD].load(Relaxed)))
}
