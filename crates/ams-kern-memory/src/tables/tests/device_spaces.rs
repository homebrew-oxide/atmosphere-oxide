// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Memory in address spaces of devices.

use ams_svc::{DeviceName, MapDeviceAddressSpaceFlag, MapDeviceAddressSpaceOption};

use super::lending::{heap, process_with_heap};
use super::*;
use crate::device_space::{DeviceAddressSpace, DeviceTable};

const START: u64 = 0x1_0000;
const SPACE_SIZE: u64 = 64 * PAGE_SIZE as u64;
const SIZE: usize = 5 * PAGE_SIZE;
const READ_WRITE: MemoryPermission = MemoryPermission::READ_WRITE;

/// Notes which pages a device can use.
#[derive(Default)]
struct Pages {
    pages: Vec<(u64, PhysicalAddress)>,
    attached: Vec<DeviceName>,
    has_failure: bool,
}

/// Returns the pages behind a range in the way that a device gets them.
fn pages_of(
    size: usize,
    device_address: u64,
    mut open: impl FnMut(usize) -> Result<MemoryRange, Error>,
) -> Result<Vec<(u64, PhysicalAddress)>, Error> {
    let mut pages = Vec::new();
    while pages.len() * PAGE_SIZE < size {
        let range = open(pages.len() * PAGE_SIZE)?;
        assert!(range.is_counted());
        for offset in (0..range.size()).step_by(PAGE_SIZE) {
            let at = device_address + (pages.len() * PAGE_SIZE) as u64;
            pages.push((at, range.start() + offset));
        }
    }
    Ok(pages)
}

impl DeviceTable for Pages {
    fn attach(&mut self, device: DeviceName, start: u64, size: u64) -> Result<(), Error> {
        assert_eq!((start, size), (START, SPACE_SIZE));
        self.attached.push(device);
        Ok(())
    }

    fn detach(&mut self, device: DeviceName) -> Result<(), Error> {
        let index = self.attached.iter().position(|other| *other == device);
        self.attached.remove(index.ok_or(svc::INVALID_STATE)?);
        Ok(())
    }

    fn map(
        &mut self,
        table: &Table,
        address: ProcessAddress,
        size: usize,
        device_address: u64,
        permission: MemoryPermission,
        is_aligned: bool,
    ) -> Result<(), Error> {
        let info = table.query(address)?;
        assert_ne!(info.device_use_count, 0);
        if self.has_failure {
            return Err(svc::OUT_OF_MEMORY);
        }
        let new = pages_of(size, device_address, |offset| {
            table.open_range_for_device_map(address + offset, size - offset, permission, is_aligned)
        })?;
        let is_used = |page: &(u64, _)| self.pages.iter().any(|other| other.0 == page.0);
        if new.iter().any(is_used) {
            return Err(svc::INVALID_CURRENT_MEMORY);
        }
        self.pages.extend(new);
        Ok(())
    }

    fn unmap(
        &mut self,
        table: &Table,
        address: ProcessAddress,
        size: usize,
        device_address: u64,
    ) -> Result<(), Error> {
        let old = pages_of(size, device_address, |offset| {
            table.open_range_for_device_unmap(address + offset, size - offset)
        })?;
        if old.iter().any(|page| !self.pages.contains(page)) {
            return Err(svc::INVALID_CURRENT_MEMORY);
        }
        self.undo_map(device_address, size);
        Ok(())
    }

    fn undo_map(&mut self, device_address: u64, size: usize) {
        let range = device_address..device_address + size as u64;
        self.pages.retain(|page| !range.contains(&page.0));
    }
}

fn option(permission: MemoryPermission) -> MapDeviceAddressSpaceOption {
    MapDeviceAddressSpaceOption::encode(permission, MapDeviceAddressSpaceFlag::empty())
}

#[test]
fn devices_use_memory_of_processes() {
    let _simulation = Simulation::new();
    let process = process_with_heap(testing::memory(), 0, 8 * PAGE_SIZE);
    let address = heap(&process) + PAGE_SIZE;
    let table = &process.table;
    let before = Snapshot::new(&process);
    let mut space = DeviceAddressSpace::new(Pages::default(), START, SPACE_SIZE);
    space.attach(DeviceName::HDA).unwrap();
    space.detach(DeviceName::HDA).unwrap();
    assert_eq!(space.detach(DeviceName::HDA), Err(svc::INVALID_STATE));

    let map = |at, is_aligned| space.map(table, address, SIZE, at, option(READ_WRITE), is_aligned);
    let unmap = |at| space.unmap(table, address, SIZE, at);
    map(START, true).unwrap();
    assert_eq!(table.query(address).unwrap().device_use_count, 1);
    let shrink = table.set_memory_permission(address, SIZE, MemoryPermission::empty());
    assert_eq!(shrink, Err(svc::INVALID_CURRENT_MEMORY));
    let last = START + SPACE_SIZE - SIZE as u64;
    map(last, false).unwrap();
    assert_eq!(table.query(address).unwrap().device_use_count, 2);

    // The entries at the other address are not for this memory.
    let both = Snapshot::new(&process);
    let wrong = START + PAGE_SIZE as u64;
    assert_eq!(unmap(wrong), Err(svc::INVALID_CURRENT_MEMORY));
    assert_eq!(map(wrong, true), Err(svc::INVALID_CURRENT_MEMORY));
    assert_eq!(Snapshot::new(&process), both);

    unmap(START).unwrap();
    unmap(last).unwrap();
    assert_eq!(unmap(last), Err(svc::INVALID_CURRENT_MEMORY));
    assert_eq!(Snapshot::new(&process), before);
    assert_eq!(space.table_mut().pages, []);
    process.end();
}

#[test]
fn errors_leave_nothing_shared() {
    let _simulation = Simulation::new();
    let process = process_with_heap(testing::memory(), 0, 8 * PAGE_SIZE);
    let address = heap(&process) + PAGE_SIZE;
    let table = &process.table;
    let before = Snapshot::new(&process);

    let failing = Pages {
        has_failure: true,
        ..Pages::default()
    };
    let space = DeviceAddressSpace::new(failing, START, SPACE_SIZE);
    let map = |space: &DeviceAddressSpace<_>, at, option| {
        space.map(table, address, SIZE, at, option, true)
    };
    let end = START + SPACE_SIZE;
    let good = option(READ_WRITE);
    let flags = MapDeviceAddressSpaceFlag::NOT_IO_REGISTER;
    let with_flags = MapDeviceAddressSpaceOption::encode(READ_WRITE, flags);
    let execute = option(MemoryPermission::READ_EXECUTE);
    for (at, option, error) in [
        (START - 1, with_flags, svc::INVALID_CURRENT_MEMORY),
        (end - 1, good, svc::INVALID_CURRENT_MEMORY),
        (end, good, svc::INVALID_CURRENT_MEMORY),
        (u64::MAX, good, svc::INVALID_CURRENT_MEMORY),
        (START, with_flags, svc::INVALID_ENUM_VALUE),
        (START, good.with_reserved(1), svc::INVALID_ENUM_VALUE),
        (START, execute, svc::INVALID_CURRENT_MEMORY),
        (START, good, svc::OUT_OF_MEMORY),
    ] {
        assert_eq!(map(&space, at, option), Err(error));
        assert_eq!(Snapshot::new(&process), before);
    }
    let unmap = |at| space.unmap(table, address, SIZE, at);
    assert_eq!(unmap(end), Err(svc::INVALID_CURRENT_MEMORY));
    assert_eq!(unmap(START), Err(svc::INVALID_CURRENT_MEMORY));

    let mut space = DeviceAddressSpace::new(Pages::default(), START, SPACE_SIZE);
    check_shortages(
        &process,
        || map(&space, START, good),
        || space.unmap(table, address, SIZE, START).unwrap(),
    );
    assert_eq!(space.table_mut().pages, []);
    assert_eq!(Snapshot::new(&process), before);
    process.end();
}
