// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use std::vec::Vec;

use ams_common::TargetFirmware;
use ams_util::TinyMt;

use super::*;
use crate::pages::manager::management_size;

const CODE: Range<u64> = 0xFFFF_FFE0_1234_5000..0xFFFF_FFE0_123F_5000;
/// The kernel is not at the start of the memory.
const PHYSICAL_CODE: u64 = 0x8006_0000;
const SLAB_SIZE: usize = 0x60_0000;
const RETAIL_POOLS: PoolSizes = PoolSizes::Four {
    application: 3285 * MIB,
    applet: 507 * MIB,
    min_system_non_secure: 0x29C_8000,
};

struct Pages {
    random: TinyMt,
    mapped: Vec<(Range<u64>, u64, RegionType)>,
}

impl Pages {
    fn new(seed: u32) -> Self {
        Self {
            random: TinyMt::from_seed(seed),
            mapped: Vec::from([(CODE, PHYSICAL_CODE, RegionType::DRAM)]),
        }
    }
}

impl StartupTable for Pages {
    fn random(&mut self, range: RangeInclusive<u64>) -> u64 {
        range.start() + self.random.next_u64() % (range.end() - range.start() + 1)
    }

    fn is_free(&self, address: u64, size: usize) -> bool {
        let end = address + size as u64;
        self.mapped
            .iter()
            .all(|(range, ..)| end <= range.start || range.end <= address)
    }

    fn map(&mut self, address: u64, physical: u64, size: usize, region_type: RegionType) {
        assert!(self.is_free(address, size));
        assert_eq!((address | physical | size as u64) % PAGE_SIZE as u64, 0);
        let range = address..address + size as u64;
        self.mapped.push((range, physical, region_type));
    }
}

/// Does what the kernel does at its start.
fn start(firmware: TargetFirmware, memory_size: usize, pools: &PoolSizes, seed: u32) -> Layout {
    let mut layout = Layout::new();
    let mut table = Pages::new(seed);
    let table = &mut table;
    let kernel = CODE.start / GIB as u64 * GIB as u64;
    let regions = &mut layout.virtual_regions;
    regions
        .insert(kernel, GIB, RegionType::KERNEL, 0, 0)
        .unwrap();
    let code_size = (CODE.end - CODE.start) as usize;
    regions
        .insert(CODE.start, code_size, RegionType::KERNEL_CODE, 0, 0)
        .unwrap();
    layout.add_devices(firmware, 0);
    let misc_size = 3 * layout.mapped_size();
    for (size, region_type) in [
        (misc_size.max(32 * MIB), RegionType::KERNEL_MISC),
        (14 * MIB, RegionType::KERNEL_STACK),
        (SLAB_SIZE, RegionType::KERNEL_SLAB),
        (128 * MIB, RegionType::KERNEL_TEMP),
    ] {
        let size = size.next_multiple_of(REGION_ALIGNMENT);
        let address = layout.place(table, size, REGION_ALIGNMENT, RegionType::KERNEL, 0);
        layout
            .virtual_regions
            .insert(address, size, region_type, 0, 0)
            .unwrap();
    }
    let device = RegionType::KERNEL_MISC_MAPPED_DEVICE;
    layout.place_mapped(table, RegionType::KERNEL, device);

    layout.add_memory(MAIN_MEMORY_START, memory_size);
    let mut next = PHYSICAL_CODE;
    let used = code_size + SLAB_SIZE + APPLET_MEMORY_SIZE;
    for (size, region_type) in [
        (code_size, RegionType::DRAM_KERNEL_CODE),
        (SLAB_SIZE, RegionType::DRAM_KERNEL_SLAB),
        (
            APPLET_MEMORY_SIZE,
            RegionType::DRAM_KERNEL_SECURE_APPLET_MEMORY,
        ),
        (
            resource_region_size(false) + code_size - used,
            RegionType::DRAM_KERNEL_TABLE_HEAP,
        ),
    ] {
        layout
            .physical_regions
            .insert(next, size, region_type, 0, 0)
            .unwrap();
        next += size as u64;
    }
    let distance = layout.add_linear_regions(table);
    for core in CoreId::all() {
        for stack in [
            RegionType::KERNEL_MISC_MAIN_STACK,
            RegionType::KERNEL_MISC_IDLE_STACK,
            RegionType::KERNEL_MISC_EXCEPTION_STACK,
        ] {
            let misc = RegionType::KERNEL_MISC;
            let address = layout.place(table, PAGE_SIZE, PAGE_SIZE, misc, PAGE_SIZE);
            layout
                .virtual_regions
                .insert(address, PAGE_SIZE, stack, core.index() as u32, 0)
                .unwrap();
            let end = address + PAGE_SIZE as u64;
            assert_eq!(layout.stack_top(core, stack).get(), end);
            // There is nothing on both sides.
            for neighbor in [address - 1, end] {
                let region = layout.virtual_regions.find(neighbor).unwrap();
                assert_eq!(region.region_type, misc);
            }
        }
    }
    let tables = RegionType::DRAM_KERNEL_INITIAL_TABLES;
    let size = 64 * PAGE_SIZE;
    layout
        .physical_regions
        .insert(next, size, tables, 0, 0)
        .unwrap();
    let tables = RegionType::VIRTUAL_DRAM_KERNEL_INITIAL_TABLES;
    layout
        .virtual_regions
        .insert(next + distance, size, tables, 0, 0)
        .unwrap();
    layout.add_pools(pools);
    check(&layout, table, distance);
    layout
}

fn check(layout: &Layout, table: &Pages, distance: u64) {
    for regions in [&layout.physical_regions, &layout.virtual_regions] {
        let mut neighbors = regions.regions().windows(2);
        assert!(neighbors.all(|pair| pair[0].last + 1 == pair[1].start));
    }
    let linear = RegionType::LINEAR_MAPPED;
    for region in layout.physical_regions.derived_from(linear) {
        let address = region.start + distance;
        assert_eq!(region.pair, Some(address));
        let other = layout.virtual_regions.find(address).unwrap();
        assert_eq!((other.start, other.size()), (address, region.size()));
        assert_eq!(other.pair, Some(region.start));
        let covers = |(range, physical, _): &(Range<u64>, u64, RegionType)| {
            range.start <= address
                && address + region.size() as u64 <= range.end
                && address - range.start == region.start - physical
        };
        assert!(table.mapped.iter().any(covers));
    }
    for region_type in [
        RegionType::DRAM_KERNEL_CODE,
        RegionType::DRAM_KERNEL_SLAB,
        RegionType::DRAM_RESERVED_EARLY,
    ] {
        let region = layout.physical_regions.find_type(region_type).unwrap();
        assert_eq!(region.pair, None);
    }
    for region in layout
        .physical_regions
        .derived_from(RegionType::SHOULD_KERNEL_MAP)
    {
        assert!(
            region
                .region_type
                .is_derived_from(RegionType::DID_KERNEL_MAP)
        );
        let address = region.pair.unwrap();
        let other = layout.virtual_regions.find(address).unwrap();
        let device = RegionType::KERNEL_MISC_MAPPED_DEVICE;
        assert_eq!(other.region_type, device);
        assert_eq!(address % 0x1000, region.start % 0x1000);
    }
    // The pools are neighbors at the end of the memory, and none has a hole.
    let user_pool = RegionType::DRAM_USER_POOL;
    let pools: Vec<_> = layout.physical_regions.derived_from(user_pool).collect();
    let extents = layout.physical_regions.extents(user_pool);
    let size: usize = pools.iter().map(|region| region.size()).sum();
    assert_eq!(size as u64, extents.end - extents.start);
    let memory = layout.physical_regions.extents(RegionType::DRAM);
    assert_eq!(extents.end, memory.end);
    let mut numbers: Vec<_> = pools.iter().map(|region| region.attributes).collect();
    numbers.sort_unstable();
    assert!(numbers.into_iter().eq(0..pools.len() as u32));

    let management = RegionType::DRAM_POOL_MANAGEMENT;
    let management = layout.physical_regions.find_type(management).unwrap();
    let needed: usize = pools.iter().map(|it| management_size(it.size())).sum();
    assert!((needed..=needed + 0x4_0000).contains(&management.size()));
    assert_eq!(management.end(), extents.start);
    let (total_size, kernel_size) = layout.memory_sizes();
    assert_eq!(total_size as u64, memory.end - memory.start);
    assert_eq!(kernel_size as u64, extents.start - memory.start);
}

fn pool_size(layout: &Layout, pool: RegionType) -> usize {
    let regions = layout.physical_regions.derived_from(pool);
    regions.map(Region::size).sum()
}

#[test]
fn new_systems_have_four_pools() {
    assert_eq!(resource_region_size(false), 0x1EF_8000);
    for seed in 0..50 {
        let layout = start(
            TargetFirmware::V18_0_0,
            MAIN_MEMORY_SIZE,
            &RETAIL_POOLS,
            seed,
        );
        let application = RegionType::DRAM_APPLICATION_POOL;
        assert_eq!(pool_size(&layout, application), 3285 * MIB);
        // It goes over the middle of the memory.
        assert_eq!(layout.physical_regions.derived_from(application).count(), 2);
        let middle = 0x1_0000_0000;
        let region = layout.physical_regions.find(middle).unwrap();
        assert_eq!((region.start, region.attributes), (middle, 1));
        let applet = RegionType::DRAM_APPLET_POOL;
        assert_eq!(pool_size(&layout, applet), 507 * MIB);
        let non_secure = RegionType::DRAM_SYSTEM_NON_SECURE_POOL;
        let non_secure = layout.physical_regions.find_type(non_secure).unwrap();
        assert!(non_secure.size() >= 0x29C_8000);
        assert!(non_secure.start.is_multiple_of(0x2_0000));
        // Nothing that is protected is after it.
        let protected = RegionType::CARVEOUT_PROTECTED;
        let protected = layout.physical_regions.extents(protected);
        assert_eq!(protected, PHYSICAL_CODE..non_secure.start);
        assert!(layout.device_address(RegionType::UART).get() != 0);
        let restricted = layout.physical_regions.find(0x7000_E400).unwrap();
        assert!(
            restricted
                .region_type
                .is_derived_from(RegionType::NO_USER_MAP)
        );
    }
}

#[test]
fn old_systems_have_two_pools() {
    for (firmware, secure) in [
        (TargetFirmware::V1_0_0, 8 * MIB),
        (TargetFirmware::V3_0_0, 53 * MIB),
        (TargetFirmware::V4_1_0, 54 * MIB + 232 * KIB),
    ] {
        let sizes = PoolSizes::before_5_0_0(firmware, 20 * MIB);
        assert_eq!(sizes, PoolSizes::Two { secure });
        let layout = start(firmware, MAIN_MEMORY_SIZE, &sizes, 5);
        assert_eq!(pool_size(&layout, RegionType::DRAM_SYSTEM_POOL), secure);
        let pools = layout
            .physical_regions
            .derived_from(RegionType::DRAM_USER_POOL);
        assert_eq!(pools.count(), 3);
        let is_old = firmware < TargetFirmware::V2_0_0;
        let power = layout.physical_regions.find(0x7000_E400).unwrap();
        assert_eq!(power.pair.is_some(), is_old);
    }
}

#[test]
fn the_middle_can_be_outside_of_the_application_pool() {
    let sizes = PoolSizes::Four {
        application: 2 * GIB,
        applet: 507 * MIB,
        min_system_non_secure: 0x29C_8000,
    };
    let layout = start(TargetFirmware::V18_0_0, MAIN_MEMORY_SIZE, &sizes, 1);
    let pools = layout
        .physical_regions
        .derived_from(RegionType::DRAM_USER_POOL);
    assert_eq!(pools.count(), 4);
    let layout = start(TargetFirmware::V18_0_0, MAIN_MEMORY_SIZE_MAX, &sizes, 2);
    assert_eq!(layout.memory_sizes().0, 8 * GIB);
}
