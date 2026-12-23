// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::alloc::Layout;
use core::fmt;
use core::mem::MaybeUninit;
use core::ptr::NonNull;

use crate::HeapOptions;
use crate::blocks::{
    AllocationMode, BlockInfo, Blocks, Direction, HEADER_SIZE, MIN_ALIGNMENT, MIN_REGION_SIZE,
};
use crate::memory::Memory;

/// A heap with blocks of any size.
///
/// Blocks are valid until they are freed or the heap is dropped. The alignment of a block is at least
/// four, and larger only on request.
#[doc(alias = "CreateExpHeap")]
pub struct ExpHeap<'a> {
    blocks: Blocks<Memory<'a>>,
}

impl<'a> ExpHeap<'a> {
    /// How many bytes a block takes in addition to its size.
    pub const BLOCK_OVERHEAD: usize = HEADER_SIZE;

    /// Creates a heap without memory, for a `static`. Every allocation fails until [`Self::init`].
    pub const fn empty() -> Self {
        Self {
            blocks: Blocks::new(
                Memory::EMPTY,
                0..0,
                HeapOptions {
                    zero_allocated: false,
                    debug_fill: false,
                },
            ),
        }
    }

    /// Creates a heap. Returns `None` if the memory is too small for a single block.
    pub fn new(memory: &'a mut [MaybeUninit<u8>], options: HeapOptions) -> Option<Self> {
        let memory = Memory::new(memory);
        let region = memory.region();
        let start = region.start.next_multiple_of(MIN_ALIGNMENT);
        let end = region.end / MIN_ALIGNMENT * MIN_ALIGNMENT;
        if end.checked_sub(start)? < MIN_REGION_SIZE {
            return None;
        }
        let mut blocks = Blocks::new(memory, start..end, options);
        blocks.init();
        Some(Self { blocks })
    }

    /// Gives memory to an [empty](Self::empty) heap.
    ///
    /// # Panics
    ///
    /// Panics if the heap has memory already, or if there is not enough for a single block.
    pub fn init(&mut self, memory: &'a mut [MaybeUninit<u8>]) {
        assert!(self.blocks.region.is_empty(), "the heap has memory");
        *self = Self::new(memory, self.blocks.options).expect("not enough memory");
    }

    /// Allocates a block. The content is undefined without [`HeapOptions::zero_allocated`].
    #[doc(alias = "AllocateFromExpHeap")]
    pub fn allocate(&mut self, layout: Layout) -> Option<NonNull<u8>> {
        self.allocate_from(layout, Direction::Front)
    }

    /// Allocates a block, looking for free memory from one of the ends.
    pub fn allocate_from(&mut self, layout: Layout, direction: Direction) -> Option<NonNull<u8>> {
        let block = self
            .blocks
            .allocate(layout.size().max(1), layout.align(), direction)?;
        Some(self.blocks.store.block(block))
    }

    /// Frees a block.
    ///
    /// # Safety
    ///
    /// The block must come from this heap and be in use. Nothing may access it afterwards.
    #[doc(alias = "FreeToExpHeap")]
    pub unsafe fn free(&mut self, block: NonNull<u8>) {
        self.blocks.free(block.addr().get());
    }

    /// Changes the size of a block without moving it. Returns the new size, which can be larger than
    /// requested, or `None` if there is no room to grow.
    ///
    /// # Safety
    ///
    /// The block must come from this heap and be in use. Nothing may access the part that goes away.
    #[doc(alias = "ResizeExpHeapMemoryBlock")]
    pub unsafe fn resize(&mut self, block: NonNull<u8>, size: usize) -> Option<usize> {
        self.blocks.resize(block.addr().get(), size)
    }

    /// Returns the record of a block.
    ///
    /// # Safety
    ///
    /// The block must come from this heap and be in use.
    pub unsafe fn block_info(&self, block: NonNull<u8>) -> BlockInfo {
        self.blocks.info(block.addr().get())
    }

    /// Returns whether an address is in the memory of the heap.
    #[doc(alias = "ContainsAddress")]
    pub fn contains(&self, address: *const u8) -> bool {
        self.blocks.region.contains(&address.addr())
    }

    /// Returns the size of the memory of the heap.
    #[doc(alias = "GetHeapTotalSize")]
    pub fn total_size(&self) -> usize {
        self.blocks.region.len()
    }

    /// Returns the size of all free blocks together. A single allocation of that size can still
    /// fail.
    #[doc(alias = "GetExpHeapTotalFreeSize")]
    pub fn total_free_size(&self) -> usize {
        self.blocks.total_free_size()
    }

    /// Returns the size of the largest block that can be allocated.
    ///
    /// # Panics
    ///
    /// Panics if `align` is not a power of two.
    #[doc(alias = "GetExpHeapAllocatableSize")]
    pub fn allocatable_size(&self, align: usize) -> usize {
        assert!(align.is_power_of_two());
        self.blocks.allocatable_size(align)
    }

    /// Gives back the free memory at the end, if there is any.
    #[doc(alias = "AdjustExpHeap")]
    pub fn take_end(&mut self) -> Option<&'a mut [MaybeUninit<u8>]> {
        let region = self.blocks.take_end()?;
        // SAFETY: The region was free, and it is no longer a part of the heap.
        Some(unsafe { self.blocks.store.give_back(region) })
    }

    #[doc(alias = "GetExpHeapAllocationMode")]
    pub fn mode(&self) -> AllocationMode {
        self.blocks.mode
    }

    #[doc(alias = "SetExpHeapAllocationMode")]
    pub fn set_mode(&mut self, mode: AllocationMode) {
        self.blocks.mode = mode;
    }

    /// Returns whether small gaps that come from the alignment can hold blocks.
    #[doc(alias = "GetExpHeapUseMarginsOfAlignment")]
    pub fn uses_margins(&self) -> bool {
        self.blocks.use_margins
    }

    #[doc(alias = "SetExpHeapUseMarginsOfAlignment")]
    pub fn set_use_margins(&mut self, use_margins: bool) {
        self.blocks.use_margins = use_margins;
    }

    /// Returns the group that new blocks get.
    #[doc(alias = "GetExpHeapGroupId")]
    pub fn group(&self) -> u8 {
        self.blocks.group
    }

    #[doc(alias = "SetExpHeapGroupId")]
    pub fn set_group(&mut self, group: u8) {
        self.blocks.group = group;
    }

    /// Returns the blocks in use, in the order of their allocation.
    #[doc(alias = "VisitExpHeapAllocatedBlocks")]
    pub fn used_blocks(&self) -> impl Iterator<Item = (NonNull<u8>, BlockInfo)> {
        let used = self.blocks.used();
        used.map(|(block, info)| (self.blocks.store.block(block), info))
    }
}

impl fmt::Debug for ExpHeap<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExpHeap")
            .field("region", &self.blocks.region)
            .finish_non_exhaustive()
    }
}
