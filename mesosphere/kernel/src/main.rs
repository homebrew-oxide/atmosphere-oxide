// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The kernel.
//!
//! [`start`] has the code that runs first on each core. [`setup`] gives the kernel
//! its memory and its other parts in the right order. [`copy`] has the functions that
//! the compiler calls for memory.

#![no_std]
#![no_main]

mod copy;
mod setup;
mod start;

use core::hint;
use core::panic::PanicInfo;

use ams_kern::{log, stop};
use ams_kern_arch::cpu;

#[panic_handler]
fn panic(info: &PanicInfo<'_>) -> ! {
    // Without a thread, the core has no exception vectors yet either.
    if cpu::thread_pointer().is_null() {
        loop {
            hint::spin_loop();
        }
    }
    if cfg!(debug_assertions) {
        log::print(format_args!("{info}\n"));
    }
    stop::panic()
}
