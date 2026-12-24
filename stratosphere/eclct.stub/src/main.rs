// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Ends at once. It takes the place of the program that sends statistics about the console.

#![cfg_attr(target_os = "horizon", no_std, no_main)]
#![deny(unsafe_code)]

#[cfg(target_os = "horizon")]
mod horizon {
    use ams_mem::StaticHeap;
    use ams_runtime::{SystemModule, system_module};

    /// Nothing allocates, but programs need a heap.
    #[global_allocator]
    static HEAP: StaticHeap<0x10> = StaticHeap::new();

    struct Nothing;

    impl SystemModule for Nothing {
        fn main() {}
    }

    system_module!(Nothing, name = "eclct.stub");
}

#[cfg(not(target_os = "horizon"))]
fn main() {}
