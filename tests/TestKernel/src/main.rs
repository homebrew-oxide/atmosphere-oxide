// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Checks the kernel from a process: threads, locks, memory, messages, and other processes with a
//! debugger.
//!
//! It runs as an initial process and needs no service. The last line is `TestKernel: ok` or
//! `TestKernel: FAILED`, with the cases that failed before it. The console turns off then, which also
//! ends an emulator.

#![cfg_attr(target_os = "horizon", no_std, no_main)]

#[cfg(target_os = "horizon")]
extern crate alloc;

#[cfg(target_os = "horizon")]
mod memory;
#[cfg(target_os = "horizon")]
mod processes;
#[cfg(target_os = "horizon")]
mod sessions;
#[cfg(target_os = "horizon")]
mod threads;
#[cfg(target_os = "horizon")]
mod util;
#[cfg(target_os = "horizon")]
mod waiting;

#[cfg(target_os = "horizon")]
mod program {
    use ams_mem::StaticHeap;
    use ams_runtime::system_module;
    use ams_test_harness::{Runner, TestProgram, finish};

    use super::*;

    /// The cases resize the heap of the kernel, so the program keeps its own heap in `.bss`.
    #[global_allocator]
    static HEAP: StaticHeap<0x4000> = StaticHeap::new();

    struct TestKernel;

    impl TestProgram for TestKernel {
        fn main() {
            threads::run();
            waiting::run();
            memory::run();
            sessions::run();
            processes::run();
            finish("TestKernel");
            util::turn_off();
        }
    }

    system_module!(Runner<TestKernel>, name = "TestKernel");
}

#[cfg(not(target_os = "horizon"))]
fn main() {}
