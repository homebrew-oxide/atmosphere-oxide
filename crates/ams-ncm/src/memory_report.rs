// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_sf::values;
use bytemuck::{Pod, Zeroable};

/// How much of some memory is in use, in bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct MemoryResourceState {
    /// The most that was in use at the same time.
    #[doc(alias = "peak_total_alloc_size")]
    pub peak_total_allocated_size: u64,
    /// The largest single allocation.
    #[doc(alias = "peak_alloc_size")]
    pub peak_allocated_size: u64,
    /// The largest allocation that is possible now.
    pub allocatable_size: u64,
    pub total_free_size: u64,
}

/// The memory of the content manager.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct MemoryReport {
    pub system_content_meta: MemoryResourceState,
    pub sd_and_user_content_meta: MemoryResourceState,
    pub game_card_content_meta: MemoryResourceState,
    pub heap: MemoryResourceState,
}

const _: () = {
    assert!(size_of::<MemoryResourceState>() == 0x20);
    assert!(size_of::<MemoryReport>() == 0x80);
};

values!(MemoryReport);
