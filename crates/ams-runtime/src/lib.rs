// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Startup, crash reports and diagnostics for system modules.
//!
//! A program implements [`SystemModule`] and names it with [`system_module!`]:
//!
//! ```
//! #![cfg_attr(target_os = "horizon", no_std, no_main)]
//!
//! struct Example;
//!
//! impl ams_runtime::SystemModule for Example {
//!     fn main() {}
//! }
//!
//! ams_runtime::system_module!(Example, name = "example");
//! ```
//!
//! It also needs a `#[global_allocator]`, or it does not build. The crate `ams-mem` has small ones, and
//! `NoHeap` is for programs that never allocate.
//!
//! The startup code relocates the program, registers the main thread and the handler for crashes,
//! asks the secure monitor for the version of the system and checks that the kernel is the expected
//! one. After that all of `ams-os` works.
//!
//! A panic or an exception ends in [`SystemModule::handle_fatal_error`]. By default it hands the
//! report to `bpc`, which reboots the console and shows it. The report has the format that the rest
//! of the system expects. For a panic because of an error result, register `x0` holds the error, and
//! `2003-0008` after a failed allocation. If the build has logs, a panic also prints its message and
//! the return addresses on the stack. A program can add its own functions for panics with
//! `ams_diag::register_abort_observer`.
//!
//! Return addresses are only found in programs with frame pointers, which need the compiler option
//! `-Cforce-frame-pointers=yes`.

#![no_std]
#![deny(unsafe_code)]

#[cfg_attr(not(target_os = "horizon"), allow(dead_code))]
mod arguments;
#[cfg_attr(not(target_os = "horizon"), allow(dead_code))]
#[allow(unsafe_code)]
mod backtrace;
#[cfg_attr(not(target_os = "horizon"), allow(dead_code))]
#[allow(unsafe_code)]
mod bpc;
#[cfg_attr(not(target_os = "horizon"), allow(dead_code))]
#[allow(unsafe_code)]
mod crash;
#[allow(unsafe_code)]
pub mod exosphere;
#[cfg_attr(not(target_os = "horizon"), allow(dead_code))]
mod firmware;
#[cfg_attr(not(target_os = "horizon"), allow(dead_code))]
#[allow(unsafe_code)]
mod memory;
#[cfg(target_os = "horizon")]
#[allow(unsafe_code)]
mod panic;
#[cfg(target_os = "horizon")]
#[allow(unsafe_code)]
mod start;

pub use arguments::Arguments;
#[cfg(target_os = "horizon")]
pub use arguments::arguments;
#[cfg(target_os = "horizon")]
pub use backtrace::{Backtrace, backtrace};
#[cfg(target_os = "horizon")]
pub use bpc::{reboot_to_fatal_error, set_reboot_payload};
#[cfg(target_os = "horizon")]
pub use firmware::{update_approximate_target_firmware, update_target_firmware};
#[doc(hidden)]
pub use nx_sys::module_name as __module_name;
#[cfg(target_os = "horizon")]
#[doc(hidden)]
pub use start::start;

use ams_common::{FatalErrorContext, TargetFirmware};

/// A program that runs in the background as a part of the system.
pub trait SystemModule {
    /// Returns the version of the system, which the startup code passes on to `ams-os`.
    ///
    /// By default it asks the secure monitor, and waits until that knows the version. A module that
    /// has to run without the secure monitor of Atmosphere can return a fixed one.
    #[must_use]
    fn target_firmware() -> TargetFirmware {
        #[cfg(target_os = "horizon")]
        return firmware::detect();
        #[cfg(not(target_os = "horizon"))]
        ams_os::target_firmware()
    }

    /// Sets up what [`Self::main`] needs, such as sessions to other modules.
    #[doc(alias("InitializeSystemModule", "Startup"))]
    fn initialize() {}

    /// Does the work of the module. The process ends when it returns.
    #[doc(alias = "Main")]
    fn main();

    /// Runs after [`Self::main`].
    #[doc(alias = "FinalizeSystemModule")]
    fn finalize() {}

    /// Reports a crash. It runs on a small stack, and any thread may be the one that crashed, so it
    /// must not depend on locks or on the heap.
    #[doc(alias = "ExceptionHandler")]
    fn handle_fatal_error(report: &FatalErrorContext) -> ! {
        #[cfg(target_os = "horizon")]
        reboot_to_fatal_error(report);
        #[cfg(not(target_os = "horizon"))]
        panic!("fatal error {:#X}", report.error_desc)
    }
}

/// Makes a type the [`SystemModule`] of the program.
///
/// Off the console it defines an empty `main`, so the program still builds there.
#[macro_export]
macro_rules! system_module {
    ($module:ty, name = $name:expr) => {
        #[cfg(target_os = "horizon")]
        $crate::__module_name!($name);

        #[cfg(target_os = "horizon")]
        #[allow(unsafe_code)]
        const _: () = {
            #[unsafe(no_mangle)]
            unsafe extern "C" fn __nx_start(_context: usize, main_thread: u32) -> ! {
                // SAFETY: the entry point calls this once, on the main thread.
                unsafe { $crate::start::<$module>(main_thread, $name) }
            }
        };

        #[cfg(not(target_os = "horizon"))]
        fn main() {
            let _ = <$module as $crate::SystemModule>::main;
        }
    };
}
