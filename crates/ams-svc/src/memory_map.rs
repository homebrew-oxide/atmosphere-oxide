// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The regions in the address space of a process.
//!
//! Names are the ones from upstream without `Address`. A 32-bit kernel has no
//! regions for larger address spaces.

const MIB: u64 = 1 << 20;
const GIB: u64 = 1 << 30;

pub const NULL_GUARD_32_SIZE: u64 = 2 * MIB;
pub const NULL_GUARD_64_SIZE: u64 = 128 * MIB;

macro_rules! derived_regions {
    () => {
        pub const MEMORY_REGION_SMALL_32_START: u64 = 0;
        pub const MEMORY_REGION_SMALL_32_END: u64 =
            MEMORY_REGION_SMALL_32_START + MEMORY_REGION_SMALL_32_SIZE;

        pub const MEMORY_REGION_LARGE_32_START: u64 = MEMORY_REGION_SMALL_32_END;
        pub const MEMORY_REGION_LARGE_32_END: u64 =
            MEMORY_REGION_LARGE_32_START + MEMORY_REGION_LARGE_32_SIZE;

        pub const SMALL_MAP_32_START: u64 = MEMORY_REGION_SMALL_32_START + NULL_GUARD_32_SIZE;
        pub const SMALL_MAP_32_END: u64 = MEMORY_REGION_SMALL_32_END;
        pub const SMALL_MAP_32_SIZE: u64 = SMALL_MAP_32_END - SMALL_MAP_32_START;

        pub const LARGE_MAP_32_START: u64 = MEMORY_REGION_LARGE_32_START;
        pub const LARGE_MAP_32_END: u64 = MEMORY_REGION_LARGE_32_END;
        pub const LARGE_MAP_32_SIZE: u64 = LARGE_MAP_32_END - LARGE_MAP_32_START;
    };
}

/// The regions under a 64-bit kernel.
pub mod arm64 {
    use super::{GIB, NULL_GUARD_32_SIZE, NULL_GUARD_64_SIZE};

    pub const MEMORY_REGION_SMALL_32_SIZE: u64 = GIB;
    pub const MEMORY_REGION_LARGE_32_SIZE: u64 = 4 * GIB - MEMORY_REGION_SMALL_32_SIZE;
    pub const MEMORY_REGION_HEAP_32_SIZE: u64 = GIB;
    pub const MEMORY_REGION_ALIAS_32_SIZE: u64 = GIB;

    pub const MEMORY_REGION_SMALL_36_SIZE: u64 = 2 * GIB;
    pub const MEMORY_REGION_LARGE_36_SIZE: u64 = 64 * GIB - MEMORY_REGION_SMALL_36_SIZE;
    pub const MEMORY_REGION_HEAP_36_SIZE: u64 = 8 * GIB;
    pub const MEMORY_REGION_ALIAS_36_SIZE: u64 = 6 * GIB;

    pub const MEMORY_REGION_SMALL_39_SIZE: u64 = 64 * GIB;
    pub const MEMORY_REGION_HEAP_39_SIZE: u64 = 8 * GIB;
    pub const MEMORY_REGION_ALIAS_39_SIZE: u64 = 64 * GIB;
    pub const MEMORY_REGION_STACK_39_SIZE: u64 = 2 * GIB;

    pub const MEMORY_REGION_39_SIZE: u64 = 512 * GIB;

    pub const MEMORY_REGION_SMALL_42_SIZE: u64 = 64 * GIB;
    pub const MEMORY_REGION_ALIAS_42_SIZE: u64 = 512 * GIB;
    pub const MEMORY_REGION_STACK_42_SIZE: u64 = 2 * GIB;

    pub const MEMORY_REGION_42_SIZE: u64 = 4096 * GIB;

    pub const SHADOW_STACK_REGION_SIZE: u64 = 4 * GIB;

    derived_regions!();

    pub const MEMORY_REGION_SMALL_36_START: u64 = 0;
    pub const MEMORY_REGION_SMALL_36_END: u64 =
        MEMORY_REGION_SMALL_36_START + MEMORY_REGION_SMALL_36_SIZE;

    pub const MEMORY_REGION_LARGE_36_START: u64 = MEMORY_REGION_SMALL_36_END;
    pub const MEMORY_REGION_LARGE_36_END: u64 =
        MEMORY_REGION_LARGE_36_START + MEMORY_REGION_LARGE_36_SIZE;

    pub const SMALL_MAP_36_START: u64 = MEMORY_REGION_SMALL_36_START + NULL_GUARD_64_SIZE;
    pub const SMALL_MAP_36_END: u64 = MEMORY_REGION_SMALL_36_END;
    pub const SMALL_MAP_36_SIZE: u64 = SMALL_MAP_36_END - SMALL_MAP_36_START;

    pub const LARGE_MAP_36_START: u64 = MEMORY_REGION_LARGE_36_START;
    pub const LARGE_MAP_36_END: u64 = MEMORY_REGION_LARGE_36_END;
    pub const LARGE_MAP_36_SIZE: u64 = LARGE_MAP_36_END - LARGE_MAP_36_START;

    pub const MAP_39_START: u64 = NULL_GUARD_64_SIZE;
    pub const MAP_39_END: u64 = MEMORY_REGION_39_SIZE;
    pub const MAP_39_SIZE: u64 = MAP_39_END - MAP_39_START;

    pub const MAP_42_START: u64 = NULL_GUARD_64_SIZE;
    pub const MAP_42_END: u64 = MEMORY_REGION_42_SIZE;
    pub const MAP_42_SIZE: u64 = MAP_42_END - MAP_42_START;
}

/// The regions under a 32-bit kernel, which only has 32-bit processes.
pub mod arm {
    use super::{GIB, MIB, NULL_GUARD_32_SIZE};

    pub const MEMORY_REGION_SMALL_32_SIZE: u64 = 512 * MIB;
    pub const MEMORY_REGION_LARGE_32_SIZE: u64 = 2 * GIB - MEMORY_REGION_SMALL_32_SIZE;
    pub const MEMORY_REGION_HEAP_32_SIZE: u64 = GIB;
    pub const MEMORY_REGION_ALIAS_32_SIZE: u64 = 512 * MIB;

    derived_regions!();
}
