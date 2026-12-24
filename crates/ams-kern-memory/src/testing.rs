// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A small system for tests on the host, with real page tables in simulated memory.

use std::boxed::Box;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Once;

use ams_common::TargetFirmware;
use ams_kern_base::resource_limit::ResourceLimit;
use ams_kern_base::simulation::NUM_PROCESSES;
use ams_kern_base::slab::{self, KRef, Object};
use ams_kern_core::address::{PAGE_SIZE, PhysicalAddress, ProcessAddress};
use ams_kern_core::resource::Resource;
use ams_util::{KIB, MIB};

use crate::layout::Layout;
use crate::layout::region::RegionType;
use crate::linear::LinearMap;
use crate::memory::{Hooks, KernelMemory, ResourceCounts};
use crate::pages::manager::Pool;
use crate::resource::SecureSystemResource;
use crate::secure::APPLET_MEMORY_SIZE;
use crate::shared::SharedMemory;
use crate::tables::Region;

pub const START: PhysicalAddress = PhysicalAddress::new(0x8000_0000);
/// For what is in [`ResourceCounts`].
const RESOURCE_SIZE: usize = 2 * MIB;
const MANAGEMENT_SIZE: usize = MIB;
/// For the first levels of the page tables of the kernel and of processes.
const ROOTS_SIZE: usize = 64 * KIB;
/// The applet pool has two ranges, and one of the system is between them.
const POOLS: [(RegionType, usize); 5] = [
    (RegionType::DRAM_APPLET_POOL, 4 * MIB),
    (RegionType::DRAM_SYSTEM_POOL, 8 * MIB),
    (RegionType::DRAM_APPLET_POOL, 4 * MIB),
    (RegionType::DRAM_SYSTEM_NON_SECURE_POOL, 4 * MIB),
    (RegionType::DRAM_APPLICATION_POOL, 40 * MIB),
];

pub const POOL_START: PhysicalAddress =
    PhysicalAddress::new(START.get() + (RESOURCE_SIZE + MANAGEMENT_SIZE + ROOTS_SIZE) as u64);
/// Memory at the end that processes can map, but not write.
pub const TRACE_BUFFER_SIZE: usize = 64 * KIB;

/// The addresses that the page table of the kernel translates.
const KERNEL_SPACE: Region = Region {
    start: ProcessAddress::new(0xFFFF_FF80_0000_0000),
    end: ProcessAddress::new(0xFFFF_FFFF_FFE0_0000),
};
pub const STACK_REGION: Region = Region {
    start: ProcessAddress::new(0xFFFF_FF90_0000_0000),
    end: ProcessAddress::new(0xFFFF_FF90_0040_0000),
};
const TEMPORARY_REGION: Region = Region {
    start: ProcessAddress::new(0xFFFF_FFA0_0000_0000),
    end: ProcessAddress::new(0xFFFF_FFA0_0800_0000),
};

const COUNTS: ResourceCounts = ResourceCounts {
    application_blocks: 256,
    system_blocks: 256,
    block_infos: 512,
    page_buffers: 8,
    thread_local_pages: 4,
    reserved_pages: 16,
};

pub fn memory() -> &'static KernelMemory {
    memory_with(&COUNTS)
}

/// Creates a new system, whose content is not freed.
pub fn memory_with(counts: &ResourceCounts) -> &'static KernelMemory {
    let memory: &'static KernelMemory = Box::leak(Box::new(KernelMemory::new(Hooks {
        entropy: |buffer| buffer.fill(3),
        protect_memory: |_, _| {},
    })));
    initialize(memory, counts);
    memory
}

/// Gives a system its memory.
///
/// # Panics
///
/// Panics if it already has some, or if there is not enough for `counts`.
pub fn initialize(memory: &'static KernelMemory, counts: &ResourceCounts) {
    let pool_size: usize = POOLS.iter().map(|(_, size)| size).sum();
    let size = POOL_START - START + pool_size + APPLET_MEMORY_SIZE + TRACE_BUFFER_SIZE;
    let linear = memory.set_linear_map(LinearMap::simulated(START, size));
    memory.random().initialize();

    let mut layout = Layout::new();
    layout.add_devices(TargetFirmware::V18_0_0, 0);
    let regions = &mut layout.physical_regions;
    let management = START + RESOURCE_SIZE;
    for (start, size, region_type) in [
        (START, size, RegionType::DRAM),
        (
            management,
            MANAGEMENT_SIZE,
            RegionType::DRAM_POOL_MANAGEMENT,
        ),
        (
            START + (size - TRACE_BUFFER_SIZE),
            TRACE_BUFFER_SIZE,
            RegionType::KERNEL_TRACE_BUFFER,
        ),
    ] {
        regions
            .insert(start.get(), size, region_type, 0, 0)
            .unwrap();
    }
    let mut next = POOL_START;
    for (number, (region_type, size)) in POOLS.into_iter().enumerate() {
        regions
            .insert(next.get(), size, region_type, number as u32, 0)
            .unwrap();
        next += size;
    }
    let layout = Box::leak(Box::new(layout));
    memory.set_layout(layout);
    memory.manager().initialize(
        linear,
        layout,
        PhysicalAddress::NULL..PhysicalAddress::NULL,
        memory.random(),
    );
    memory.initialize_resources(START, RESOURCE_SIZE, counts, false);
    memory.set_secure_applet_memory(next);
    let roots = management + MANAGEMENT_SIZE;
    memory.initialize_page_tables(
        roots,
        KERNEL_SPACE,
        STACK_REGION,
        TEMPORARY_REGION,
        roots + PAGE_SIZE,
        NUM_PROCESSES,
    );
    assert_eq!(memory.manager().free_size(), pool_size);
    assert_eq!(memory.manager().pool_size(Pool::Applet), 8 * MIB);
}

/// Returns whether `run` panics. The simulation of the test stays usable.
pub fn panics(run: impl FnOnce()) -> bool {
    catch_unwind(AssertUnwindSafe(run)).is_err()
}

/// Returns a limit for a number of bytes.
pub fn limit(size: usize) -> KRef<ResourceLimit> {
    static MEMORY: Once = Once::new();
    MEMORY.call_once(|| {
        ResourceLimit::slab().initialize(Box::leak(Box::new_uninit_slice(8)));
        SecureSystemResource::slab().initialize(Box::leak(Box::new_uninit_slice(8)));
        SharedMemory::slab().initialize(Box::leak(Box::new_uninit_slice(8)));
    });
    // Those of earlier tests are still there.
    slab::destroy_closed();
    let limit = ResourceLimit::slab().allocate().unwrap().share();
    limit
        .set_limit(Resource::PhysicalMemory, size as i64)
        .unwrap();
    limit
}

/// Returns how much memory counts for a limit.
pub fn used_memory(limit: &KRef<ResourceLimit>) -> usize {
    limit.accounts().current(Resource::PhysicalMemory) as usize
}
