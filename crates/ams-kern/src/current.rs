// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The thread that calls this, and its process.

use ams_kern_base::slab::{KRef, Object};
use ams_kern_base::thread::{self, NUM_BOOT_THREADS};

use crate::process::Process;
use crate::thread::Thread;

/// Returns the current thread.
///
/// # Panics
///
/// Panics on the threads that start the cores and on the idle threads, which are
/// no objects.
#[doc(alias = "GetCurrentThread")]
pub fn thread() -> KRef<Thread> {
    thread::current()
        .key()
        .index()
        .checked_sub(NUM_BOOT_THREADS)
        .and_then(|index| Thread::slab().get(index))
        .expect("the current thread is no object")
}

/// Returns the process of the current thread.
///
/// # Panics
///
/// Panics on a thread of the kernel.
#[doc(alias = "GetCurrentProcess")]
pub fn process() -> KRef<Process> {
    let key = thread::current().key();
    let process = thread::at(key.index()).process();
    let index = process
        .expect("the current thread has no process")
        .key()
        .index();
    Process::slab()
        .get(index)
        .expect("a thread keeps its process")
}
