// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Gives everything in the kernel its place in memory.
//!
//! The kernel does this in two steps, because its first stack is only mapped where
//! it is in memory. [`Arrangement::new`] still uses that mapping and makes the real
//! stacks. [`Arrangement::finish`] runs on one of them and removes the mapping.

use core::ops::{Range, RangeInclusive};

use ams_common::TargetFirmware;
use ams_kern_core::address::{PAGE_SIZE, PhysicalAddress, VirtualAddress};
use ams_kern_core::cpu::{CoreId, NUM_CORES};
use ams_kern_core::page_table::{Access, Attributes, MemoryType, Shareability};
use ams_kern_memory::layout::region::RegionType;
use ams_kern_memory::layout::{
    Layout, REGION_ALIGNMENT, StartupTable, VIRTUAL_SPACE, resource_region_size,
};
use ams_kern_memory::secure::APPLET_MEMORY_SIZE;
use ams_util::{GIB, MIB};

use crate::image::Handover;
use crate::loader::{CODE, DATA, MainMemory};
use crate::machine::{Machine, random_between};
use crate::pages::{PageAllocator, Pages, SparePages};
use crate::tables::Tables;

const DEVICE: Attributes = Attributes::new(
    Access::KernelReadWrite,
    MemoryType::Device,
    Shareability::Outer,
    true,
);
const UNCACHED_DATA: Attributes = DATA.with_memory_type(MemoryType::NormalNotCacheable);

const STACKS: [RegionType; 3] = [
    RegionType::KERNEL_MISC_MAIN_STACK,
    RegionType::KERNEL_MISC_IDLE_STACK,
    RegionType::KERNEL_MISC_EXCEPTION_STACK,
];

/// The main thread of the first core prepares everything, which needs more than one
/// page.
const START_STACK_SIZE: usize = 4 * PAGE_SIZE;

fn stack_size(core: CoreId, stack: RegionType) -> usize {
    if core == CoreId::FIRST && stack == RegionType::KERNEL_MISC_MAIN_STACK {
        START_STACK_SIZE
    } else {
        PAGE_SIZE
    }
}

/// The region for everything small, which has much more space than it needs.
#[doc(alias = "MiscRegionMinimumSize")]
const MIN_MISC_SIZE: usize = 32 * MIB;
#[doc(alias = "TempRegionSize")]
const TEMP_SIZE: usize = 128 * MIB;

/// How many pages the start code needs to be mapped where it is.
const NUM_SPARE_PAGES: usize = 2;

/// What decides about the memory layout.
#[derive(Clone, Debug)]
pub struct Input {
    /// Where the kernel is mapped, up to the end of its bss.
    pub code: Range<VirtualAddress>,
    pub handover: Handover,
    pub memory: MainMemory,
    pub firmware: TargetFirmware,
    /// The number of the serial port for logs.
    pub log_port: usize,
    #[doc(alias = "ShouldIncreaseThreadResourceLimit")]
    pub has_more_threads: bool,
    /// The size of the memory for all slabs.
    #[doc(alias = "CalculateTotalSlabHeapSize")]
    pub slab_size: usize,
}

/// The page tables while the regions get their places.
struct Mapper<'a, M> {
    machine: &'a mut M,
    tables: Tables,
    pages: PageAllocator,
}

impl<M: Machine> Mapper<'_, M> {
    fn map_as(&mut self, address: u64, physical: u64, size: usize, attributes: Attributes) {
        self.tables.map(
            self.machine,
            &mut self.pages,
            VirtualAddress::new(address),
            PhysicalAddress::new(physical),
            size,
            attributes,
        );
    }

    /// Maps the stacks of a core, each with an unused page on both sides.
    #[doc(alias = "MapStackForCore")]
    fn add_stacks(&mut self, layout: &mut Layout, core: CoreId) {
        for stack in STACKS {
            let size = stack_size(core, stack);
            let misc = RegionType::KERNEL_MISC;
            let address = layout.place(self, size, PAGE_SIZE, misc, PAGE_SIZE);
            layout
                .virtual_regions
                .insert(address, size, stack, core.index() as u32, 0)
                .expect("the place is free");
            for offset in (0..size).step_by(PAGE_SIZE) {
                let page = self.pages.allocate_page(self.machine);
                self.map_as(address + offset as u64, page.get(), PAGE_SIZE, DATA);
            }
        }
    }
}

impl<M: Machine> StartupTable for Mapper<'_, M> {
    fn random(&mut self, range: RangeInclusive<u64>) -> u64 {
        random_between(self.machine, *range.start(), *range.end())
    }

    fn is_free(&self, address: u64, size: usize) -> bool {
        let address = VirtualAddress::new(address);
        self.tables.is_free(self.machine, address, size)
    }

    fn map(&mut self, address: u64, physical: u64, size: usize, region_type: RegionType) {
        let attributes = if !region_type.is_derived_from(RegionType::DRAM) {
            DEVICE
        } else if region_type.is_derived_from(RegionType::UNCACHED) {
            UNCACHED_DATA
        } else {
            DATA
        };
        self.map_as(address, physical, size, attributes);
    }
}

/// Places a region of the kernel at a random address, `offset` after a multiple of
/// [`REGION_ALIGNMENT`].
fn add_region(
    layout: &mut Layout,
    table: &mut impl StartupTable,
    offset: usize,
    size: usize,
    region_type: RegionType,
) -> u64 {
    let needed_size = (offset + size).next_multiple_of(REGION_ALIGNMENT);
    let kernel = RegionType::KERNEL;
    let start = layout.place(table, needed_size, REGION_ALIGNMENT, kernel, 0);
    let address = start + offset as u64;
    layout
        .virtual_regions
        .insert(address, size, region_type, 0, 0)
        .expect("the place is free");
    address
}

/// The memory of a kernel that has its stacks, but still the mapping of the loader.
#[derive(Debug)]
pub struct Arrangement {
    tables: Tables,
    pages: PageAllocator,
    spare_pages: SparePages<NUM_SPARE_PAGES>,
    /// Where the first page tables start.
    tables_start: PhysicalAddress,
    /// What to add to the physical address of memory for processes to get the one
    /// that the kernel uses.
    pub distance: u64,
}

impl Arrangement {
    /// Places and maps the regions of the kernel, its devices, all memory for
    /// processes and the first stacks of all cores.
    ///
    /// # Panics
    ///
    /// Panics if something does not fit.
    #[doc(alias = "InitializeCorePhase1")]
    pub fn new(
        machine: &mut impl Machine,
        tables: Tables,
        input: &Input,
        layout: &mut Layout,
    ) -> Self {
        let mut mapper = Mapper {
            machine,
            tables,
            pages: input.handover.pages,
        };
        let mapper = &mut mapper;
        let code_size = input.code.end - input.code.start;
        let kernel = input.code.start.align_down(GIB).get();
        let kernel_size = (VIRTUAL_SPACE.end - kernel).min(GIB as u64) as usize;
        for (start, size, region_type) in [
            (kernel, kernel_size, RegionType::KERNEL),
            (input.code.start.get(), code_size, RegionType::KERNEL_CODE),
        ] {
            layout
                .virtual_regions
                .insert(start, size, region_type, 0, 0)
                .expect("nothing else is there");
        }
        layout.add_devices(input.firmware, input.log_port);

        let stacks_size = NUM_CORES * STACKS.len() * 2 * PAGE_SIZE + START_STACK_SIZE;
        let misc_size = 3 * (stacks_size + layout.mapped_size());
        let misc_size = misc_size
            .max(MIN_MISC_SIZE)
            .next_multiple_of(REGION_ALIGNMENT);
        add_region(layout, mapper, 0, misc_size, RegionType::KERNEL_MISC);
        let stack_size = if input.has_more_threads { 24 } else { 14 } * MIB;
        add_region(layout, mapper, 0, stack_size, RegionType::KERNEL_STACK);
        let code = PhysicalAddress::new(input.handover.initial_processes.kernel_address);
        let slab = code + code_size;
        let slab_size = input.slab_size.next_multiple_of(PAGE_SIZE);
        // Large blocks fit if both addresses have the same offset.
        let offset = slab.offset_in(REGION_ALIGNMENT);
        let slab_address = add_region(layout, mapper, offset, slab_size, RegionType::KERNEL_SLAB);
        add_region(layout, mapper, 0, TEMP_SIZE, RegionType::KERNEL_TEMP);
        let device = RegionType::KERNEL_MISC_MAPPED_DEVICE;
        layout.place_mapped(mapper, RegionType::KERNEL, device);

        let memory = input.memory;
        layout.add_memory(memory.kernel_start(memory.start), memory.intended_size);
        let tables_start = slab + resource_region_size(input.has_more_threads);
        let applet = slab + slab_size;
        let heap = applet + APPLET_MEMORY_SIZE;
        for (range, region_type) in [
            (code..slab, RegionType::DRAM_KERNEL_CODE),
            (slab..applet, RegionType::DRAM_KERNEL_SLAB),
            (applet..heap, RegionType::DRAM_KERNEL_SECURE_APPLET_MEMORY),
            (heap..tables_start, RegionType::DRAM_KERNEL_TABLE_HEAP),
        ] {
            let size = range.end - range.start;
            layout
                .physical_regions
                .insert(range.start.get(), size, region_type, 0, 0)
                .expect("the memory is not used yet");
        }
        mapper.map_as(slab_address, slab.get(), slab_size, DATA);
        let slab_address = VirtualAddress::new(slab_address);
        mapper
            .tables
            .shuffle_unused(mapper.machine, slab_address, slab_size);

        let distance = layout.add_linear_regions(mapper);
        for core in CoreId::all() {
            mapper.add_stacks(layout, core);
        }
        Self {
            tables: mapper.tables,
            spare_pages: SparePages::new(mapper.machine, &mut mapper.pages),
            pages: mapper.pages,
            tables_start,
            distance,
        }
    }

    /// Removes the mapping of the loader, except for the page with the start code
    /// at `start_code`. The other cores need that one to turn on their memory
    /// management unit.
    ///
    /// Returns where the root tables of all processes go, which are not empty yet.
    /// Only the pools are missing in the layout then.
    ///
    /// `machine` has to use the memory with [`Arrangement::distance`].
    #[doc(alias = "InitializeCorePhase2")]
    #[doc(alias = "FinalizeIdentityMapping")]
    pub fn finish(
        mut self,
        machine: &mut impl Machine,
        start_code: VirtualAddress,
        num_processes: usize,
        layout: &mut Layout,
    ) -> PhysicalAddress {
        let start_code = self.tables.physical_address(machine, start_code);
        let start_page = start_code.align_down(PAGE_SIZE);
        self.tables.unmap_identity(machine);
        self.tables.map(
            machine,
            &mut self.spare_pages,
            VirtualAddress::new(start_page.get()),
            start_page,
            PAGE_SIZE,
            CODE,
        );
        let roots = self.pages.end();
        let start = self.tables_start.get();
        let size = roots + num_processes * PAGE_SIZE - self.tables_start;
        for (regions, start, region_type) in [
            (
                &mut layout.physical_regions,
                start,
                RegionType::DRAM_KERNEL_INITIAL_TABLES,
            ),
            (
                &mut layout.virtual_regions,
                start + self.distance,
                RegionType::VIRTUAL_DRAM_KERNEL_INITIAL_TABLES,
            ),
        ] {
            regions
                .insert(start, size, region_type, 0, 0)
                .expect("the memory is not used yet");
        }
        roots
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use ams_kern_memory::layout::PoolSizes;
    use ams_kern_memory::layout::region::Region;

    use super::*;
    use crate::loader::{self, Loaded, load};
    use crate::testing::{Image, START, Simulated};

    const KERNEL: PhysicalAddress = PhysicalAddress::new(START.get() + 0x6_0000);
    const SLAB_SIZE: usize = 0x60_0800;
    const NUM_PROCESSES: usize = 80;
    const POOLS: PoolSizes = PoolSizes::Four {
        application: 2 * GIB,
        applet: 507 * MIB,
        min_system_non_secure: 0x29C_8000,
    };

    fn image() -> Image {
        Image {
            rodata: 0x7_0000,
            rodata_end: 0x9_0000,
            data_end: 0x9_1000,
            bss_end: 0xD_0000,
            layout: 0x7_0014,
            system_registers: 0x7_0100,
            dynamic: 0x7_1000,
            init_array_size: 0,
            relocations: Vec::new(),
        }
    }

    /// Where the page is in the image that stays mapped, and the code in it.
    const START_PAGE: usize = 0x7_0000;
    const START_CODE: usize = START_PAGE + 0x7C;

    struct Fixture {
        machine: Simulated,
        loaded: Loaded,
        input: Input,
        layout: Layout,
        roots: PhysicalAddress,
        distance: u64,
    }

    impl Fixture {
        fn new(seed: u64, real_size: usize, has_more_threads: bool) -> Self {
            let image = image();
            let mut machine = Simulated::with_seed(START, 8 * GIB, seed);
            image.store(&mut machine, KERNEL);
            let memory = MainMemory {
                start: START,
                real_size,
                intended_size: 4 * GIB,
            };
            let loaded = load(
                &mut machine,
                &loader::Input {
                    kernel: KERNEL,
                    layout: KERNEL + image.layout,
                    initial_processes: KERNEL + image.bss_end,
                    loader: KERNEL + 0xE_0000..KERNEL + 0xF_0000,
                    memory,
                    resource_size: resource_region_size(has_more_threads),
                },
            );
            let input = Input {
                code: loaded.address..loaded.address + image.bss_end,
                handover: loaded.handover,
                memory,
                firmware: TargetFirmware::V18_0_0,
                log_port: 0,
                has_more_threads,
                slab_size: SLAB_SIZE,
            };
            let mut layout = Layout::new();
            let arrangement = Arrangement::new(&mut machine, loaded.tables, &input, &mut layout);
            let distance = arrangement.distance;
            machine.distance = distance;
            let start_code = loaded.address + START_CODE;
            let roots = arrangement.finish(&mut machine, start_code, NUM_PROCESSES, &mut layout);
            layout.add_pools(&POOLS);
            Self {
                machine,
                loaded,
                input,
                layout,
                roots,
                distance,
            }
        }

        fn physical(&self, address: u64) -> PhysicalAddress {
            let address = VirtualAddress::new(address);
            self.loaded.tables.physical_address(&self.machine, address)
        }

        fn is_free(&self, address: u64, size: usize) -> bool {
            let address = VirtualAddress::new(address);
            self.loaded.tables.is_free(&self.machine, address, size)
        }

        /// Panics if a range has other attributes.
        fn check_attributes(&mut self, address: u64, size: usize, expected: Attributes) {
            let address = VirtualAddress::new(address);
            let tables = &mut self.loaded.tables;
            tables.reprotect(&mut self.machine, address, size, expected, expected);
        }

        fn virtual_region(&self, region_type: RegionType) -> Region {
            let region = self.layout.virtual_regions.find_type(region_type);
            *region.expect("the region has a place")
        }

        fn check(&mut self) {
            let image = image();
            let kernel_start = self.input.memory.kernel_start(KERNEL);
            let code = self.virtual_region(RegionType::KERNEL_CODE);
            assert_eq!(code.start, self.loaded.address.get());
            assert_eq!(code.size(), image.bss_end);
            let slab = self.virtual_region(RegionType::KERNEL_SLAB);
            assert_eq!(slab.size(), 0x60_1000);
            self.check_attributes(slab.start, slab.size(), DATA);
            let start = VirtualAddress::new(slab.start);
            let tables = &self.loaded.tables;
            let physical = tables.physical_start(&self.machine, start, slab.size());
            assert_eq!(physical, kernel_start + image.bss_end);
            for region_type in [RegionType::KERNEL_STACK, RegionType::KERNEL_TEMP] {
                let region = self.virtual_region(region_type);
                assert!(self.is_free(region.start, region.size()));
            }
            self.check_devices();
            self.check_stacks();
            self.check_linear_memory();

            // Only one page is left in the lower half.
            let page = self.physical(self.loaded.address.get() + START_PAGE as u64);
            self.check_attributes(page.get(), PAGE_SIZE, CODE);
            assert_eq!(self.physical(page.get()), page);
            assert!(self.is_free(0, page.get() as usize));
            let after = page.get() + PAGE_SIZE as u64;
            assert!(self.is_free(after, 16 * GIB));
        }

        fn check_devices(&mut self) {
            for (device, expected) in [
                (RegionType::UART, 0x7000_6000),
                (RegionType::INTERRUPT_DISTRIBUTOR, 0x5004_1000),
                (RegionType::INTERRUPT_CPU_INTERFACE, 0x5004_2000),
            ] {
                let address = self.layout.device_address(device).get();
                assert_eq!(self.physical(address).get(), expected);
                self.check_attributes(address, PAGE_SIZE, DEVICE);
            }
        }

        fn check_stacks(&mut self) {
            let tables = RegionType::DRAM_KERNEL_INITIAL_TABLES;
            let tables = *self.layout.physical_regions.find_type(tables).unwrap();
            let mut pages = Vec::new();
            for core in CoreId::all() {
                for stack in STACKS {
                    let end = self.layout.stack_top(core, stack).get();
                    let size = stack_size(core, stack);
                    let start = end - size as u64;
                    self.check_attributes(start, size, DATA);
                    assert!(self.is_free(end, PAGE_SIZE));
                    assert!(self.is_free(start - PAGE_SIZE as u64, PAGE_SIZE));
                    for address in (start..end).step_by(PAGE_SIZE) {
                        let page = self.physical(address);
                        assert!((tables.start..self.roots.get()).contains(&page.get()));
                        pages.push(page);
                    }
                }
            }
            pages.sort_unstable();
            pages.dedup();
            assert_eq!(pages.len(), NUM_CORES * STACKS.len() + 3);
            let roots_end = self.roots + NUM_PROCESSES * PAGE_SIZE;
            assert_eq!(tables.end(), roots_end.get());
        }

        fn check_linear_memory(&mut self) {
            let linear = RegionType::LINEAR_MAPPED;
            let regions = self.layout.physical_regions.derived_from(linear);
            let regions: Vec<_> = regions.map(|region| (region.start, region.last)).collect();
            for (start, last) in regions {
                for physical in [start, last] {
                    assert_eq!(self.physical(physical + self.distance).get(), physical);
                }
            }
            let kernel = self
                .layout
                .physical_regions
                .extents(RegionType::DRAM_KERNEL_BASE);
            let resource_size = resource_region_size(self.input.has_more_threads);
            let start = self.input.memory.kernel_start(KERNEL).get();
            assert_eq!(kernel.start, start);
            let tables = start + (image().bss_end + resource_size) as u64;
            let region = self.layout.physical_regions.find(tables).unwrap();
            assert_eq!(region.start, tables);
            let expected = RegionType::DRAM_KERNEL_INITIAL_TABLES;
            assert_eq!(region.region_type, expected);
            // The kernel and its slabs are only at one address.
            let code = start + self.distance;
            assert!(self.is_free(code, image().bss_end + SLAB_SIZE));
        }
    }

    #[test]
    fn everything_has_a_place() {
        let mut addresses = Vec::new();
        for seed in 1..10 {
            let mut fixture = Fixture::new(seed, 4 * GIB, seed % 2 == 0);
            fixture.check();
            addresses.push(fixture.distance);
        }
        addresses.dedup();
        assert!(addresses.len() > 5);
    }

    #[test]
    fn the_kernel_can_be_in_the_middle_of_the_memory() {
        let mut fixture = Fixture::new(3, 6 * GIB, false);
        fixture.check();
        let memory = fixture.layout.physical_regions.extents(RegionType::DRAM);
        let start = (START + GIB).get();
        assert_eq!(memory, start..start + 4 * GIB as u64);
    }
}
