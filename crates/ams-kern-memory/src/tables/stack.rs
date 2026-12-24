// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::sync::atomic::Ordering::Relaxed;

use ams_kern_core::address::{PAGE_SIZE, ProcessAddress, VirtualAddress};
use ams_kern_core::memory::{Permission, State};
use ams_results::{Error, svc};

use crate::memory::KernelMemory;
use crate::pages::buffer::PageBuffer;

/// The value of the bytes that a thread has not used yet.
const UNUSED: u8 = 0xCC;

/// The stack of a thread in the kernel, which is one page.
///
/// Nothing is mapped next to it, so a thread that uses too much of its stack
/// crashes and cannot change something else.
///
/// Dropping it can block, so that cannot happen with a lock of the scheduler or a
/// spin lock.
#[derive(Debug)]
pub struct KernelStack {
    page: PageBuffer,
    address: ProcessAddress,
}

impl KernelStack {
    pub fn new(memory: &'static KernelMemory) -> Result<Self, Error> {
        let page = PageBuffer::new(memory).ok_or(svc::OUT_OF_RESOURCE)?;
        if cfg!(debug_assertions) {
            memory.linear().fill(page.address(), PAGE_SIZE, UNUSED);
        }
        let address = memory.page_table().map_physical_in(
            memory.stack_region(),
            page.address(),
            1,
            PAGE_SIZE,
            State::KERNEL,
            Permission::KERNEL_READ_WRITE,
        )?;
        Ok(Self { page, address })
    }

    /// Returns how many bytes of the stack were ever in use. Only a kernel with debug
    /// assertions knows that, for others it is the whole stack.
    #[doc(alias = "GetKernelStackUsage")]
    pub fn usage(&self) -> usize {
        const UNUSED_WORD: u64 = u64::from_ne_bytes([UNUSED; _]);
        const WORD_SIZE: usize = size_of::<u64>();

        let memory = self.page.memory().linear();
        let is_used = |&offset: &usize| {
            memory.word(self.page.address() + offset).load(Relaxed) != UNUSED_WORD
        };
        let first = (0..PAGE_SIZE).step_by(WORD_SIZE).find(is_used);
        PAGE_SIZE - first.unwrap_or(PAGE_SIZE)
    }

    /// Returns the address after the last byte, where an empty stack starts.
    #[doc(alias = "GetKernelStackTop")]
    pub fn end(&self) -> VirtualAddress {
        VirtualAddress::new((self.address + PAGE_SIZE).get())
    }
}

impl Drop for KernelStack {
    #[doc(alias = "CleanupKernelStack")]
    fn drop(&mut self) {
        let table = self.page.memory().page_table();
        table
            .unmap(self.address, 1, State::KERNEL)
            .expect("the stack is mapped");
    }
}
