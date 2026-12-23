// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What exists once and belongs to no process.

use core::sync::atomic::Ordering::Relaxed;
use core::sync::atomic::{AtomicBool, AtomicU32};

use ams_kern_arch::SetOnce;
use ams_kern_base::resource_limit::ResourceLimit;
use ams_kern_base::sched;
use ams_kern_base::slab::KRef;
use ams_kern_core::scheduler::Suspension;
use bitflags::bitflags;

bitflags! {
    /// What the kernel does beyond its normal work.
    #[doc(alias = "KTargetSystem")]
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct Settings: u32 {
        #[doc(alias = "IsDebugMode")]
        const DEBUG_MODE = 1 << 0;
        #[doc(alias = "IsDebugMode2")]
        const DEBUG_MODE_2 = 1 << 1;
        const DEBUG_LOGGING = 1 << 2;
        /// Processes can handle exceptions themselves.
        const USER_EXCEPTION_HANDLERS = 1 << 3;
        const DEBUG_MEMORY_FILL = 1 << 4;
        /// Processes can use the performance counters.
        const USER_PMU_ACCESS = 1 << 5;
        const KERNEL_DEBUGGING = 1 << 6;
        const DYNAMIC_RESOURCE_LIMITS = 1 << 7;
    }
}

static SETTINGS: AtomicU32 = AtomicU32::new(0);

static IS_READY: AtomicBool = AtomicBool::new(false);
static SYSTEM_RESOURCE_LIMIT: SetOnce<KRef<ResourceLimit>> = SetOnce::new();

/// Returns the settings, which are empty until [`set_settings`].
pub fn settings() -> Settings {
    Settings::from_bits_retain(SETTINGS.load(Relaxed))
}

pub fn set_settings(settings: Settings) {
    SETTINGS.store(settings.bits(), Relaxed);
}

/// Returns whether the kernel is ready to run threads of processes.
#[doc(alias = "GetState")]
pub fn is_ready() -> bool {
    IS_READY.load(Relaxed)
}

/// Lets all threads run that were started until now.
#[doc(alias = "ResumeThreadsSuspendedForInit")]
pub fn set_ready() {
    let mut scheduler = sched::lock();
    IS_READY.store(true, Relaxed);
    scheduler.resume_all(Suspension::INIT);
}

/// Returns the limit for the kernel and the processes that it starts itself.
///
/// # Panics
///
/// Panics before [`set_system_resource_limit`].
#[doc(alias = "GetSystemResourceLimit")]
pub fn system_resource_limit() -> &'static KRef<ResourceLimit> {
    SYSTEM_RESOURCE_LIMIT
        .get()
        .expect("there is no system resource limit yet")
}

pub fn set_system_resource_limit(limit: KRef<ResourceLimit>) {
    SYSTEM_RESOURCE_LIMIT.set(limit);
}
