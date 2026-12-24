// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Checks the supervisor calls of the kernel.
//!
//! It needs no service: everything it prints goes to `OutputDebugString`. It runs as an initial
//! process with `test-svc.json`, and as an installed program with `test-svc.npdm.json`. The last line
//! is `TestSvc: ok` or `TestSvc: FAILED` with the cases that failed before it. The program then stays.

#![cfg_attr(target_os = "horizon", no_std, no_main)]

#[cfg(target_os = "horizon")]
mod heap_size;
#[cfg(target_os = "horizon")]
mod memory_permission;
#[cfg(target_os = "horizon")]
mod preemption_priority;
#[cfg(target_os = "horizon")]
mod sleep_thread;
#[cfg(target_os = "horizon")]
mod thread_creation;
#[cfg(target_os = "horizon")]
mod thread_pinning;
#[cfg(target_os = "horizon")]
mod util;

#[cfg(target_os = "horizon")]
mod program {
    use ams_mem::StaticHeap;
    use ams_os::thread::{self, IdealCore};
    use ams_runtime::system_module;
    use ams_test_harness::{Runner, TestProgram, finish};
    use ams_util::TimeSpan;

    use super::*;

    /// The tests resize the heap of the kernel, so the program keeps its own heap in `.bss`.
    #[global_allocator]
    static HEAP: StaticHeap<0x10> = StaticHeap::new();

    struct TestSvc;

    impl TestProgram for TestSvc {
        fn main() {
            let thread = thread::current();
            thread.set_core_mask(IdealCore::Core(3), 1 << 3);
            thread.set_priority(0);

            // The order of upstream: by source file, then by line.
            preemption_priority::run();
            heap_size::run();
            memory_permission::run();
            sleep_thread::run();
            thread_creation::run();
            thread_pinning::run();
            finish("TestSvc");

            loop {
                thread::sleep(TimeSpan::from_secs(1));
            }
        }
    }

    system_module!(Runner<TestSvc>, name = "TestSvc");
}

#[cfg(not(target_os = "horizon"))]
fn main() {}
