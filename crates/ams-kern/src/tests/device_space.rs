// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_kern_core::address::{PAGE_SIZE, PhysicalAddress};
use ams_reg::Register;
use ams_svc::{
    DeviceName, MapDeviceAddressSpaceFlag, MapDeviceAddressSpaceOption, MemoryPermission,
};
use ams_tegra::mc::{self, Mc};

use super::*;
use crate::memory;
use crate::simulation::memory_controller::translate;

pub(super) const GIB: u64 = 1 << 30;
const SECTION_SIZE: usize = 4 << 20;
const PAGE: u64 = PAGE_SIZE as u64;
/// Enough for a block of [`SECTION_SIZE`], wherever the memory is.
const SIZE: usize = 0x60_0000;
const READ: MemoryPermission = MemoryPermission::READ;
pub(super) const READ_WRITE: MemoryPermission = MemoryPermission::READ_WRITE;
pub(super) const HDA: Register<Mc> = mc::SMMU_HDA_ASID;

/// Runs a process with a heap of [`SIZE`] until its end. All memory must be free
/// then.
pub(super) fn run(main: impl Fn(ProcessAddress) + Send + Sync + 'static) {
    let kernel = Kernel::new();
    let free = kernel.run(free_memory);
    kernel.run(|| {
        run_to_end(&new_process(WITH_HEAP, &CALLS, move |_| {
            let process = current::process();
            main(process.page_table().set_heap_size(SIZE).unwrap());
        }));
    });
    assert_eq!(kernel.run(free_memory), free);
}

/// Returns the free memory and the number of page tables.
fn free_memory() -> (usize, usize) {
    let resource = ams_kern_memory::resource::SystemResource::System(memory::get());
    let tables = resource.tables().slab();
    (memory::get().manager().free_size(), tables.used())
}

pub(super) fn map(
    space: &DeviceSpace,
    address: ProcessAddress,
    size: usize,
    device_address: u64,
    permission: MemoryPermission,
) -> Result<()> {
    let option =
        MapDeviceAddressSpaceOption::encode(permission, MapDeviceAddressSpaceFlag::empty());
    let process = current::process();
    space.map(
        process.page_table(),
        address,
        size,
        device_address,
        option,
        true,
    )
}

pub(super) fn unmap(
    space: &DeviceSpace,
    address: ProcessAddress,
    size: usize,
    at: u64,
) -> Result<()> {
    space.unmap(current::process().page_table(), address, size, at)
}

fn physical_address(address: ProcessAddress) -> PhysicalAddress {
    let process = current::process();
    process.page_table().physical_address(address).unwrap()
}

/// Checks each page that a device sees.
pub(super) fn check_pages(
    device: Register<Mc>,
    at: u64,
    address: ProcessAddress,
    size: usize,
    writes: bool,
) {
    for offset in (0..size).step_by(PAGE_SIZE) {
        let expected = physical_address(address + offset) + 0x18;
        let found = translate(device, at + offset as u64 + 0x18);
        assert_eq!(found, Some((expected, writes)), "at {offset:#x}");
    }
    assert_eq!(translate(device, at - 1), None);
    assert_eq!(translate(device, at + size as u64), None);
}

pub(super) fn check_nothing(device: Register<Mc>, at: u64, size: usize) {
    for offset in (0..size).step_by(PAGE_SIZE) {
        assert_eq!(
            translate(device, at + offset as u64),
            None,
            "at {offset:#x}"
        );
    }
}

#[test]
fn devices_see_the_memory_of_a_process() {
    run(|heap| {
        const AT: u64 = 0x1000_0000 - 3 * PAGE;
        const PART: usize = 8 * PAGE_SIZE;
        let space = DeviceSpace::create(0, 4 * GIB).unwrap();
        assert_eq!(translate(HDA, AT), None);
        space.attach(DeviceName::HDA).unwrap();
        // The pages are in two sections.
        map(&space, heap, PART, AT, READ_WRITE).unwrap();
        check_pages(HDA, AT, heap, PART, true);
        assert_eq!(translate(mc::SMMU_DC_ASID, AT), None);

        // Addresses are only free once.
        let last = AT + PART as u64 - PAGE;
        let again = map(&space, heap, PAGE_SIZE, last, READ);
        assert_eq!(again, Err(svc::INVALID_CURRENT_MEMORY));
        check_pages(HDA, AT, heap, PART, true);

        // The entries must be for this memory.
        let wrong = unmap(&space, heap + PAGE_SIZE, PAGE_SIZE, AT);
        assert_eq!(wrong, Err(svc::INVALID_CURRENT_MEMORY));
        unmap(&space, heap, PAGE_SIZE, AT).unwrap();
        check_pages(HDA, AT + PAGE, heap + PAGE_SIZE, PART - PAGE_SIZE, true);
        unmap(&space, heap + PAGE_SIZE, PART - PAGE_SIZE, AT + PAGE).unwrap();
        check_nothing(HDA, AT, PART);

        map(&space, heap, PART, AT, READ).unwrap();
        check_pages(HDA, AT, heap, PART, false);
        space.detach(DeviceName::HDA).unwrap();
        check_nothing(HDA, AT, PART);
        space.attach(DeviceName::DC).unwrap();
        check_pages(mc::SMMU_DC_ASID, AT, heap, PART, false);

        // The end of the space takes the memory from all devices.
        drop(space);
        slab::destroy_closed();
        check_nothing(mc::SMMU_DC_ASID, AT, PART);
    });
}

#[test]
fn large_blocks_need_no_table() {
    run(|heap| {
        const LAST_PAGE: usize = SECTION_SIZE - PAGE_SIZE;
        let is_block = |start: &ProcessAddress| {
            let physical = physical_address(*start);
            physical.is_aligned(SECTION_SIZE)
                && physical_address(*start + LAST_PAGE) == physical + LAST_PAGE
        };
        let mut starts = (0..=SIZE - SECTION_SIZE)
            .step_by(PAGE_SIZE)
            .map(|offset| heap + offset);
        let start = starts.find(is_block).expect("the heap has a large block");

        const AT: u64 = 7 * SECTION_SIZE as u64;
        let space = DeviceSpace::create(0, 4 * GIB).unwrap();
        space.attach(DeviceName::HDA).unwrap();
        let (_, tables) = free_memory();
        map(&space, start, SECTION_SIZE, AT, READ_WRITE).unwrap();
        assert_eq!(free_memory().1, tables);
        check_pages(HDA, AT, start, SECTION_SIZE, true);
        for (offset, size) in [(0, PAGE_SIZE), (PAGE_SIZE, SECTION_SIZE - PAGE_SIZE)] {
            let result = unmap(&space, start + offset, size, AT + offset as u64);
            assert_eq!(result, Err(svc::INVALID_CURRENT_MEMORY));
        }
        // The start of the block is not at the start of the entry.
        let wrong = unmap(&space, start, PAGE_SIZE, AT + PAGE);
        assert_eq!(wrong, Err(svc::INVALID_CURRENT_MEMORY));
        check_pages(HDA, AT, start, SECTION_SIZE, true);
        unmap(&space, start, SECTION_SIZE, AT).unwrap();
        check_nothing(HDA, AT, SECTION_SIZE);

        // Another alignment needs tables.
        map(&space, start, SECTION_SIZE, AT + PAGE, READ_WRITE).unwrap();
        assert_eq!(free_memory().1, tables + 2);
        check_pages(HDA, AT + PAGE, start, SECTION_SIZE, true);
        unmap(&space, start, SECTION_SIZE, AT + PAGE).unwrap();
        assert_eq!(free_memory().1, tables);
        check_nothing(HDA, AT, 2 * SECTION_SIZE);
    });
}

#[test]
fn some_devices_have_addresses_above_4_gib() {
    run(|heap| {
        let create =
            |start, size| DeviceSpace::create(start, size).inspect_err(|_| slab::destroy_closed());
        for (start, size) in [(0, 0), (PAGE, 16 * GIB), (u64::MAX, 2), (16 * GIB, PAGE)] {
            let error = create(start, size).err();
            assert_eq!(error, Some(svc::INVALID_MEMORY_REGION));
        }
        let space = create(3 * GIB, 13 * GIB).unwrap();
        let narrow = space.attach(DeviceName::VIC);
        assert_eq!(narrow, Err(svc::INVALID_COMBINATION));
        assert_eq!(space.attach(DeviceName(39)), Err(svc::NOT_FOUND));
        assert_eq!(space.detach(DeviceName(39)), Err(svc::NOT_FOUND));
        space.attach(DeviceName::HDA).unwrap();
        assert_eq!(space.attach(DeviceName::HDA), Err(svc::BUSY));
        assert_eq!(space.detach(DeviceName::DC), Err(svc::INVALID_STATE));
        let other = create(0, 4 * GIB).unwrap();
        assert_eq!(other.attach(DeviceName::HDA), Err(svc::BUSY));
        other.attach(DeviceName::VIC).unwrap();

        let last = 16 * GIB - PAGE;
        for at in [3 * GIB, 8 * GIB - PAGE, last] {
            map(&space, heap, PAGE_SIZE, at, READ_WRITE).unwrap();
            let found = translate(HDA, at);
            assert_eq!(found, Some((physical_address(heap), true)));
            assert_eq!(
                translate(HDA, at % (4 * GIB) + 4 * GIB).is_some(),
                at < 8 * GIB && at > 4 * GIB
            );
            unmap(&space, heap, PAGE_SIZE, at).unwrap();
            assert_eq!(translate(HDA, at), None);
        }
        map(&space, heap, 2 * PAGE_SIZE, 8 * GIB - PAGE, READ_WRITE).unwrap();
        check_pages(HDA, 8 * GIB - PAGE, heap, 2 * PAGE_SIZE, true);
    });
}

#[test]
fn only_so_many_directories_exist() {
    let kernel = Kernel::new();
    kernel.run(|| {
        let tables = free_memory().1;
        // The numbers for 123 directories are left.
        let spaces: Vec<_> = (0..30)
            .map(|_| crate::smmu::SmmuTable::new(0, 16 * GIB).unwrap())
            .collect();
        assert_eq!(free_memory().1, tables + 120);
        let error = crate::smmu::SmmuTable::new(0, 16 * GIB).err();
        assert_eq!(error, Some(svc::OUT_OF_RESOURCE));
        assert_eq!(free_memory().1, tables + 120);
        let rest = crate::smmu::SmmuTable::new(0, 12 * GIB).unwrap();
        drop((spaces, rest));
        assert_eq!(free_memory().1, tables);
        crate::smmu::SmmuTable::new(0, 16 * GIB).unwrap();
    });
}
