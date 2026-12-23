// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Buffers that several storages share.

#[allow(unsafe_code)]
mod buddy_heap;
mod buffer_manager;
mod utils;

pub use buddy_heap::BuddyHeap;
pub use buffer_manager::FileSystemBufferManager;
pub use utils::{
    ManagedBuffer, ScopedBufferManagerContext, allocate_buffer, enable_blocking_allocation,
    retry_until_allocated, retry_until_allocated_with,
};

#[cfg(test)]
pub(crate) mod tests {
    use bytemuck::{Pod, Zeroable};
    use std::vec;

    /// Memory of a multiple of 4 KiB as the pools need it.
    #[repr(C, align(0x1000))]
    #[derive(Clone, Copy, Pod, Zeroable)]
    struct Page([u8; 0x1000]);

    /// Returns memory that begins at a multiple of 4 KiB and is never freed.
    pub fn leak(size: usize) -> &'static mut [u8] {
        let pages = vec![Page([0; 0x1000]); size.div_ceil(0x1000)];
        &mut bytemuck::cast_slice_mut(pages.leak())[..size]
    }
}
