// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The memory of the kernel, from which processes and threads get theirs.

use ams_kern_base::secure_monitor;
use ams_kern_memory::memory::{Hooks, KernelMemory};

/// The number of the range that the memory controller protects for processes.
const PROTECTED_RANGE: usize = 1;

static MEMORY: KernelMemory = KernelMemory::new(Hooks {
    entropy: secure_monitor::fill_random,
    protect_memory: |start, size| secure_monitor::protect_memory(PROTECTED_RANGE, start, size),
});

/// Returns the memory, which the start of the kernel has to set up.
#[doc(alias = "GetMemoryManager")]
#[doc(alias = "GetKernelPageTable")]
pub fn get() -> &'static KernelMemory {
    &MEMORY
}

#[doc(alias = "GenerateRandom")]
pub fn random() -> u64 {
    MEMORY.random().next_u64()
}
