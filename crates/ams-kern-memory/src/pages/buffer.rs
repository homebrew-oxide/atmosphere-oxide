// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_kern_core::address::PhysicalAddress;

use crate::memory::KernelMemory;

/// A page that the kernel uses for itself, for example as a stack. It is not from a
/// pool, and it starts with zeros.
#[derive(Debug)]
#[doc(alias = "KPageBuffer")]
pub struct PageBuffer {
    memory: &'static KernelMemory,
    page: PhysicalAddress,
}

impl PageBuffer {
    /// Returns `None` if all pages are in use.
    #[doc(alias = "AllocateChecked")]
    pub fn new(memory: &'static KernelMemory) -> Option<Self> {
        let linear = memory.linear();
        let page = memory.resources().page_buffers.allocate(linear, None)?;
        linear.clear_page(page);
        Some(Self { memory, page })
    }

    #[doc(alias = "GetPhysicalAddress")]
    pub fn address(&self) -> PhysicalAddress {
        self.page
    }

    pub(crate) fn memory(&self) -> &'static KernelMemory {
        self.memory
    }
}

impl Drop for PageBuffer {
    #[doc(alias = "FreeChecked")]
    fn drop(&mut self) {
        let buffers = &self.memory.resources().page_buffers;
        buffers.free(self.memory.linear(), self.page);
    }
}
