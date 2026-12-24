// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Memory that only this process uses.

use core::ops::{Deref, DerefMut, Range};
use core::ptr::{NonNull, slice_from_raw_parts_mut, with_exposed_provenance_mut};

use ams_results::{Error, Result, os, svc};
use ams_svc::{HEAP_SIZE_ALIGNMENT, Handle, MemoryPermission};
use ams_svc_user::{
    map_insecure_physical_memory, map_physical_memory_unsafe, set_heap_size,
    unmap_insecure_physical_memory, unmap_physical_memory_unsafe,
};

use super::{check_size, convert, set_memory_permission, set_memory_uncached};
use crate::address_space::AddressSpace;
use crate::random::random_for_address;
use crate::sync::Mutex;
use crate::{abort_with, expect_success};

/// The unit in which the heap is divided into blocks, and in which it grows.
#[doc(alias = "MemoryBlockUnitSize")]
#[doc(alias = "MemoryHeapUnitSize")]
pub const MEMORY_BLOCK_UNIT_SIZE: usize = HEAP_SIZE_ALIGNMENT;

/// The heap that the kernel gives the process. Nothing else may use `svcSetHeapSize`.
#[doc(alias = "MemoryHeapManager")]
struct Heap {
    range: Range<usize>,
    free: FreeBlocks,
}

static HEAP: Mutex<Heap> = Mutex::new(Heap {
    range: 0..0,
    free: FreeBlocks(None),
});

/// The parts of the heap that nobody uses, in a list that is stored in the parts themselves.
struct FreeBlocks(Option<&'static mut FreeBlock>);

#[doc(alias = "FreeMemoryNode")]
struct FreeBlock {
    size: usize,
    next: Option<&'static mut FreeBlock>,
}

impl FreeBlock {
    fn range(&self) -> Range<usize> {
        let start = core::ptr::from_ref(self).addr();
        start..start + self.size
    }
}

impl FreeBlocks {
    fn iter(&self) -> impl Iterator<Item = Range<usize>> {
        core::iter::successors(self.0.as_deref(), |block| block.next.as_deref())
            .map(FreeBlock::range)
    }

    /// Removes the first block that fulfills a condition.
    fn take(&mut self, condition: impl Fn(&Range<usize>) -> bool) -> Option<Range<usize>> {
        let mut link = &mut self.0;
        while !condition(&link.as_ref()?.range()) {
            link = &mut link.as_mut()?.next;
        }
        let block = link.take()?;
        let range = block.range();
        *link = block.next.take();
        // The memory must not tell its next user anything about addresses.
        block.size = 0;
        Some(range)
    }

    /// Adds a block and merges it with its neighbors.
    ///
    /// # Safety
    ///
    /// The range must be mapped for reads and writes, aligned to the unit of blocks, and nothing
    /// else may use it.
    #[doc(alias = "AddToFreeSpaceUnsafe")]
    unsafe fn insert(&mut self, mut range: Range<usize>) {
        if let Some(before) = self.take(|other| other.end == range.start) {
            range.start = before.start;
        }
        if let Some(after) = self.take(|other| other.start == range.end) {
            range.end = after.end;
        }
        let block = with_exposed_provenance_mut::<FreeBlock>(range.start);
        let content = FreeBlock {
            size: range.end - range.start,
            next: self.0.take(),
        };
        // SAFETY: The caller gives up the memory, and there is room in every block.
        unsafe { block.write(content) };
        // SAFETY: It was just written, and only the list knows it.
        self.0 = Some(unsafe { &mut *block });
    }

    /// Takes memory from the smallest block that is large enough.
    #[doc(alias = "AllocateFromHeap")]
    fn allocate(&mut self, size: usize) -> Option<usize> {
        let large_enough = self.iter().filter(|range| range.len() >= size);
        let best = large_enough.min_by_key(|range| (range.len(), range.start))?;
        let range = self.take(|range| *range == best)?;
        if range.len() > size {
            // SAFETY: The rest of the block was free before.
            unsafe { self.insert(range.start + size..range.end) };
        }
        Some(range.start)
    }
}

impl Heap {
    #[doc(alias = "SetHeapSize")]
    fn resize(&mut self, size: usize) -> Result {
        let old_size = self.range.len();
        if size > old_size {
            // SAFETY: The heap only grows, so everything that is in use stays.
            let start = unsafe { set_heap_size(size) }.map_err(|error| match error {
                svc::OUT_OF_MEMORY | svc::LIMIT_REACHED | svc::OUT_OF_RESOURCE => os::OUT_OF_MEMORY,
                error => abort_with(error),
            })?;
            let start = start.expose_provenance();
            self.range = start..start + size;
            // SAFETY: The kernel has just mapped these pages.
            unsafe { self.free.insert(start + old_size..start + size) };
        } else if size < old_size {
            let end = self.range.end;
            let new_end = self.range.start + size;
            let is_unused = |block: &Range<usize>| block.end == end && block.start <= new_end;
            let last = self.free.take(is_unused).ok_or(os::BUSY)?;
            if last.start < new_end {
                // SAFETY: It is the part of the free block that stays.
                unsafe { self.free.insert(last.start..new_end) };
            }
            // SAFETY: The end of the heap was free, and it is not in the list any more.
            expect_success(unsafe { set_heap_size(size) });
            self.range.end = new_end;
        }
        Ok(())
    }
}

/// Resizes the heap of the process, from which [`MemoryBlock::from_heap`] takes memory. Fails with
/// [`os::BUSY`] if a block at the end is in use.
///
/// A program that never calls this has no heap. In tests, all simulations of a process share one
/// record of the heap, so set the size to zero again at the end, and use it in one test at a time.
///
/// # Panics
///
/// Panics if the size is not a multiple of [`MEMORY_BLOCK_UNIT_SIZE`].
#[doc(alias = "SetMemoryHeapSize")]
pub fn set_memory_heap_size(size: usize) -> Result {
    assert!(size.is_multiple_of(MEMORY_BLOCK_UNIT_SIZE));
    HEAP.lock().resize(size)
}

/// Returns where the heap of the process begins, or zero before the first call of
/// [`set_memory_heap_size`].
#[doc(alias = "GetMemoryHeapAddress")]
pub fn memory_heap_address() -> usize {
    HEAP.lock().range.start
}

/// Returns the size of the heap of the process.
#[doc(alias = "GetMemoryHeapSize")]
pub fn memory_heap_size() -> usize {
    HEAP.lock().range.len()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pool {
    Heap,
    Insecure,
    Unsafe,
}

/// Memory that belongs to this process alone. It goes back to where it came from on drop.
///
/// The contents of a new block are arbitrary.
#[derive(Debug)]
pub struct MemoryBlock {
    memory: NonNull<[u8]>,
    pool: Pool,
}

// SAFETY: The block owns its memory, which is not tied to a thread.
unsafe impl Send for MemoryBlock {}
// SAFETY: A shared block only gives shared access to its memory.
unsafe impl Sync for MemoryBlock {}

impl MemoryBlock {
    fn new(address: usize, size: usize, pool: Pool) -> Self {
        let memory = slice_from_raw_parts_mut(with_exposed_provenance_mut(address), size);
        let memory = NonNull::new(memory).expect("the kernel never maps the address zero");
        Self { memory, pool }
    }

    /// Takes memory from the heap, which needs [`set_memory_heap_size`] first.
    ///
    /// # Panics
    ///
    /// Panics if the size is zero or not a multiple of [`MEMORY_BLOCK_UNIT_SIZE`].
    #[doc(alias = "AllocateMemoryBlock")]
    pub fn from_heap(size: usize) -> Result<Self> {
        assert!(size > 0 && size.is_multiple_of(MEMORY_BLOCK_UNIT_SIZE));
        let address = HEAP.lock().free.allocate(size).ok_or(os::OUT_OF_MEMORY)?;
        Ok(Self::new(address, size, Pool::Heap))
    }

    /// \[15.0.0+\] Takes memory from the pool that insecure hardware can access.
    ///
    /// # Panics
    ///
    /// Panics if the size is zero or not a multiple of a page, or if the kernel fails for another
    /// reason than a lack of memory.
    #[doc(alias = "AllocateInsecureMemory")]
    pub fn from_insecure_pool(size: usize) -> Result<Self> {
        const ERRORS: &[(Error, Error)] = &[
            (svc::OUT_OF_MEMORY, os::OUT_OF_MEMORY),
            (
                svc::INVALID_CURRENT_MEMORY,
                os::INVALID_CURRENT_MEMORY_STATE,
            ),
        ];
        let map = |address| {
            // SAFETY: The kernel only maps memory at a free address.
            unsafe { map_insecure_physical_memory(with_exposed_provenance_mut(address), size) }
        };
        Self::map(size, Pool::Insecure, ERRORS, map)
    }

    /// \[5.0.0+\] Takes memory from the pool that is called unsafe because the GPU can access it.
    ///
    /// # Panics
    ///
    /// Panics if the size is zero or not a multiple of a page, or if the kernel fails for another
    /// reason than a lack of memory.
    #[doc(alias = "AllocateUnsafeMemory")]
    pub fn from_unsafe_pool(size: usize) -> Result<Self> {
        const ERRORS: &[(Error, Error)] = &[
            (svc::OUT_OF_RESOURCE, os::OUT_OF_RESOURCE),
            (svc::OUT_OF_MEMORY, os::OUT_OF_MEMORY),
            (
                svc::INVALID_CURRENT_MEMORY,
                os::INVALID_CURRENT_MEMORY_STATE,
            ),
            (svc::LIMIT_REACHED, os::OUT_OF_MEMORY),
        ];
        let map = |address| {
            // SAFETY: The kernel only maps memory at a free address.
            unsafe { map_physical_memory_unsafe(with_exposed_provenance_mut(address), size) }
        };
        Self::map(size, Pool::Unsafe, ERRORS, map)
    }

    fn map(
        size: usize,
        pool: Pool,
        errors: &[(Error, Error)],
        map: impl Fn(usize) -> Result,
    ) -> Result<Self> {
        check_size(size);
        let address = AddressSpace::for_mappings(Handle::CURRENT_PROCESS).map_at_random_address(
            size,
            0,
            &mut random_for_address,
            |address| convert(map(address), errors),
            |address| drop(Self::new(address, size, pool)),
        )?;
        Ok(Self::new(address, size, pool))
    }

    /// Returns the memory without a limit on how long it lives. It never goes back.
    pub fn leak(self) -> &'static mut [u8] {
        let mut memory = core::mem::ManuallyDrop::new(self).memory;
        // SAFETY: The block owned the memory and is gone.
        unsafe { memory.as_mut() }
    }
}

impl Deref for MemoryBlock {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        // SAFETY: The block owns this mapped memory.
        unsafe { self.memory.as_ref() }
    }
}

impl DerefMut for MemoryBlock {
    fn deref_mut(&mut self) -> &mut [u8] {
        // SAFETY: The block owns this mapped memory.
        unsafe { self.memory.as_mut() }
    }
}

impl Drop for MemoryBlock {
    #[doc(alias = "FreeMemoryBlock")]
    #[doc(alias = "FreeInsecureMemory")]
    #[doc(alias = "FreeUnsafeMemory")]
    fn drop(&mut self) {
        let address: *mut u8 = self.memory.as_ptr().cast();
        let size = self.memory.len();
        match self.pool {
            Pool::Heap => {
                // SAFETY: Nothing uses the memory any more.
                unsafe {
                    set_memory_permission(self.memory.as_ptr(), MemoryPermission::READ_WRITE)
                };
                // SAFETY: As above.
                unsafe { set_memory_uncached(self.memory.as_ptr(), false) };
                let start = address.expose_provenance();
                // SAFETY: The block came from the heap, and nothing uses it any more.
                unsafe { HEAP.lock().free.insert(start..start + size) };
            }
            Pool::Insecure => {
                // SAFETY: Nothing uses the memory any more.
                expect_success(unsafe { unmap_insecure_physical_memory(address, size) });
            }
            Pool::Unsafe => {
                // SAFETY: Nothing uses the memory any more.
                expect_success(unsafe { unmap_physical_memory_unsafe(address, size) });
            }
        }
    }
}
