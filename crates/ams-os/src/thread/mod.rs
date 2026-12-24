// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Threads.
//!
//! A [`ThreadStorage`] holds the stack of a thread and its [`Thread`], which is the record that the
//! rest of the system knows about it. It is meant for a `static`, so the memory use of a program is
//! known when it is built, and creating a thread allocates nothing:
//!
//! ```
//! # ams_svc_user::simulation::run(|| -> ams_results::Result {
//! use ams_os::thread::{ThreadOptions, ThreadStorage};
//!
//! static WORKER: ThreadStorage<0x4000> = ThreadStorage::new();
//!
//! let options = ThreadOptions::new("Worker", 10);
//! let worker = WORKER.spawn(&options, || { /* work */ })?;
//! worker.join();
//! # Ok(()) }).unwrap();
//! ```
//!
//! The closure is stored on the stack of the new thread. A program with several threads needs less
//! memory with [`ThreadStorages`].

mod local;
mod record;
mod storage;
pub mod system;

pub use local::ThreadLocalSlot;
#[cfg(target_os = "horizon")]
pub use record::register_main_thread;
pub use record::{Thread, ThreadName};
pub use storage::{JoinHandle, ThreadOptions, ThreadSlot, ThreadStorage, ThreadStorages};

use ams_common::TargetFirmware;
use ams_svc::{Handle, InfoType, YieldType};
use ams_svc_user::{current_processor_number, info, sleep_thread};
use ams_util::TimeSpan;

use crate::{expect_success, target_firmware};

#[doc(alias = "HighestThreadPriority")]
pub const HIGHEST_PRIORITY: i32 = 0;
#[doc(alias = "DefaultThreadPriority")]
pub const DEFAULT_PRIORITY: i32 = 16;
#[doc(alias = "LowestThreadPriority")]
pub const LOWEST_PRIORITY: i32 = 31;
/// The highest priority of threads in system modules.
#[doc(alias = "HighestSystemThreadPriority")]
pub const HIGHEST_SYSTEM_PRIORITY: i32 = -12;
/// The lowest priority of threads in system modules.
#[doc(alias = "LowestSystemThreadPriority")]
pub const LOWEST_SYSTEM_PRIORITY: i32 = 35;

/// The size of the longest thread name with the zero at its end.
#[doc(alias = "ThreadNameLengthMax")]
pub const NAME_SIZE: usize = 0x20;

#[doc(alias = "ThreadSuspendCountMax")]
pub const MAX_SUSPEND_COUNT: u8 = 127;

/// Stacks begin and end at a multiple of this.
#[doc(alias = "ThreadStackAlignment")]
pub const STACK_ALIGNMENT: usize = 0x1000;

/// The core that a thread should run on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdealCore {
    Core(u8),
    /// Any core that the thread may use.
    #[doc(alias = "IdealCoreDontCare")]
    Any,
    /// The core that the process has as its default.
    #[doc(alias = "IdealCoreUseDefault")]
    ProcessDefault,
    /// The core from before.
    #[doc(alias = "IdealCoreNoUpdate")]
    Unchanged,
}

impl IdealCore {
    pub(crate) const fn raw(self) -> i32 {
        match self {
            Self::Core(core) => core as i32,
            Self::Any => -1,
            Self::ProcessDefault => -2,
            Self::Unchanged => -3,
        }
    }
}

/// Returns the record of the current thread.
///
/// # Panics
///
/// Panics on the main thread before the startup code has registered it, and on threads that this
/// crate did not create.
#[doc(alias = "GetCurrentThread")]
pub fn current() -> &'static Thread {
    record::current()
}

/// Lets other threads with the same priority run.
#[doc(alias = "YieldThread")]
pub fn yield_now() {
    let kind = match target_firmware() >= TargetFirmware::V4_0_0 {
        true => YieldType::WITH_CORE_MIGRATION,
        false => YieldType::WITHOUT_CORE_MIGRATION,
    };
    sleep_thread(kind.0);
}

/// Pauses the current thread for at least the given time.
#[doc(alias = "SleepThread")]
pub fn sleep(time: TimeSpan) {
    // Zero and negative values mean something else to the kernel.
    if time > TimeSpan::ZERO {
        sleep_thread(time.as_nanos());
    }
}

/// Returns the core that runs the current thread.
#[doc(alias = "GetCurrentCoreNumber")]
#[doc(alias = "GetCurrentProcessorNumber")]
pub fn current_core() -> u32 {
    current_processor_number()
}

/// Returns the cores that threads of the process may use, with one bit for each.
#[doc(alias = "GetThreadAvailableCoreMask")]
pub fn available_cores() -> u64 {
    expect_success(info(InfoType::CORE_MASK, Handle::CURRENT_PROCESS, 0))
}
