// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The thread that calls this, and its process.

use ams_kern_base::slab::{KeptRef, Object};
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
pub fn thread() -> KeptRef<Thread> {
    let index = thread::current().key().index();
    let index = index.checked_sub(NUM_BOOT_THREADS);
    let index = index.expect("the current thread is no object");
    // SAFETY: A thread has a reference to itself, which only another thread drops
    // after it has ended.
    unsafe { Thread::slab().get_kept(index) }
}

/// Returns the process of the current thread.
///
/// # Panics
///
/// Panics on a thread of the kernel.
#[doc(alias = "GetCurrentProcess")]
pub fn process() -> KeptRef<Process> {
    let index = thread::current().process_index();
    let index = index.expect("the current thread has no process");
    // SAFETY: A thread has a reference to its process until it is destroyed.
    unsafe { Process::slab().get_kept(index) }
}
