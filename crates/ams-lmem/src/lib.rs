// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Small heaps on memory that the caller provides.
//!
//! - [`ExpHeap`] has blocks of any size. Each one costs [`ExpHeap::BLOCK_OVERHEAD`] bytes, and looking
//!   for a free block takes time that grows with their number.
//! - [`UnitHeap`] has blocks of one size, without overhead and in constant time.
//!
//! The heaps keep their records in the free memory and in front of the blocks. They have no lock. To
//! share one, put it into a mutex.
//!
//! The bookkeeping works on addresses and is free of unsafe code. Only the module that turns an
//! address into memory is not.

#![no_std]
#![deny(unsafe_code)]

mod blocks;
#[allow(unsafe_code)]
mod exp_heap;
#[allow(unsafe_code)]
mod memory;
#[allow(unsafe_code)]
mod unit_heap;
mod units;

pub use blocks::{AllocationMode, BlockInfo, Direction};
pub use exp_heap::ExpHeap;
pub use unit_heap::UnitHeap;

/// What a heap writes into memory that changes hands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[doc(alias = "CreateOption")]
pub struct HeapOptions {
    /// New blocks are zero.
    #[doc(alias = "CreateOption_ZeroClear")]
    pub zero_allocated: bool,
    /// Free memory and new blocks get a pattern that is easy to spot in a dump.
    #[doc(alias = "CreateOption_DebugFill")]
    pub debug_fill: bool,
}

impl HeapOptions {
    #[doc(alias = "FillType_Unallocated")]
    pub const UNALLOCATED_PATTERN: u32 = 0xC3C3_C3C3;
    #[doc(alias = "FillType_Allocated")]
    pub const ALLOCATED_PATTERN: u32 = 0xF3F3_F3F3;
    #[doc(alias = "FillType_Freed")]
    pub const FREED_PATTERN: u32 = 0xD3D3_D3D3;

    fn unallocated(self) -> Option<u32> {
        self.debug_fill.then_some(Self::UNALLOCATED_PATTERN)
    }

    fn allocated(self) -> Option<u32> {
        match self.zero_allocated {
            true => Some(0),
            false => self.debug_fill.then_some(Self::ALLOCATED_PATTERN),
        }
    }

    fn freed(self) -> Option<u32> {
        self.debug_fill.then_some(Self::FREED_PATTERN)
    }
}
