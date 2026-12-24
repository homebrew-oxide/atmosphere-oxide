// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Checks the stack of the main thread. The last line is `TestStack: ok`.

#![cfg_attr(target_os = "horizon", no_std, no_main)]
#![deny(unsafe_code)]

use core::hint::black_box;

use ams_os::thread;
use ams_test_harness::{Runner, TestProgram, case, finish, print, require};

#[cfg(target_os = "horizon")]
#[global_allocator]
static HEAP: ams_mem::StaticHeap<0x10> = ams_mem::StaticHeap::new();

struct TestStack;

impl TestProgram for TestStack {
    fn main() {
        case("thread stack", || {
            print(format_args!("Getting thread stack"));
            let (stack, stack_size) = thread::current().stack_region();
            let end = stack + stack_size;
            print(format_args!("Got thread stack: {stack:#x}-{end:#x}"));

            let variable = 0u8;
            let address = core::ptr::from_ref(black_box(&variable)).addr();
            print(format_args!("&stack variable address: {address:#x}"));
            require!(stack <= address && address < end);
        });
        print(format_args!("All tests completed!"));
        finish("TestStack");
    }
}

ams_runtime::system_module!(Runner<TestStack>, name = "TestStack");
