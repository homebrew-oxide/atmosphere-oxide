// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_kern::simulation::memory_controller::translate;
use ams_kern_core::address::{PhysicalAddress, ProcessAddress};
use ams_results::svc;
use ams_svc::{DeviceName, SvcId};
use ams_tegra::mc;

use super::memory::{FREE, HEAP_SIZE, LAST_PAGE, PAGE, new_heap};
use super::*;

const READ: u64 = 1;
const WRITE: u64 = 2;
const READ_WRITE: u64 = 3;

const DC: u64 = DeviceName::DC.0 as u64;
const HDA: u64 = DeviceName::HDA.0 as u64;
const GIB: u64 = 1 << 30;
const BLOCK: u64 = 4 << 20;

/// Where a device has the memory of the tests.
const AT: u64 = 0x1000_0000;

fn physical_address(address: u64) -> PhysicalAddress {
    let process = current::process();
    let table = process.page_table();
    table
        .physical_address(ProcessAddress::new(address))
        .unwrap()
}

fn new_space() -> u64 {
    let id = SvcId::CreateDeviceAddressSpace;
    call(id, &[0, 0, 4 * GIB]).unwrap()[0]
}

#[test]
fn spaces_have_devices() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        assert_errors(
            SvcId::CreateDeviceAddressSpace,
            &[
                (&[0, 1, PAGE], svc::INVALID_MEMORY_REGION),
                (&[0, 0, PAGE + 1], svc::INVALID_MEMORY_REGION),
                (&[0, 0, 0], svc::INVALID_MEMORY_REGION),
                (&[0, LAST_PAGE, PAGE], svc::INVALID_MEMORY_REGION),
                (&[0, 16 * GIB, PAGE], svc::INVALID_MEMORY_REGION),
            ],
        );
        slab::destroy_closed();
        let (space, other) = (new_space(), new_space());
        let (attach, detach) = (
            SvcId::AttachDeviceAddressSpace,
            SvcId::DetachDeviceAddressSpace,
        );
        for id in [attach, detach] {
            assert_errors(
                id,
                &[
                    (&[99, BAD_HANDLE], svc::INVALID_HANDLE),
                    (&[HDA, THIS_PROCESS], svc::INVALID_HANDLE),
                    (&[99, space], svc::NOT_FOUND),
                ],
            );
        }
        call(attach, &[HDA, space]).unwrap();
        assert_errors(attach, &[(&[HDA, other], svc::BUSY)]);
        assert_errors(
            detach,
            &[
                (&[HDA, other], svc::INVALID_STATE),
                (&[DC, space], svc::INVALID_STATE),
            ],
        );
        call(detach, &[HDA, space]).unwrap();
        call(attach, &[HDA, other]).unwrap();
    });
}

/// Checks the errors for ranges that all three calls have in the same order.
fn check_ranges(id: SvcId, space: u64, address: u64) {
    let process = THIS_PROCESS;
    let bad = BAD_HANDLE;
    let is_unmap = id == SvcId::UnmapDeviceAddressSpace;
    let permission = if is_unmap { READ } else { 0 };
    assert_errors(
        id,
        &[
            (&[bad, bad, address + 1, 1, AT + 1, 0], svc::INVALID_ADDRESS),
            (&[bad, bad, address, 1, AT + 1, 0], svc::INVALID_ADDRESS),
            (&[bad, bad, address, 1, AT, 0], svc::INVALID_SIZE),
            (&[bad, bad, address, 0, AT, 0], svc::INVALID_SIZE),
            (
                &[bad, bad, LAST_PAGE, PAGE, LAST_PAGE, permission],
                svc::INVALID_CURRENT_MEMORY,
            ),
            (
                &[bad, bad, BLOCK - PAGE, PAGE, LAST_PAGE, permission],
                svc::INVALID_MEMORY_REGION,
            ),
            (&[bad, process, FREE, PAGE, AT, READ], svc::INVALID_HANDLE),
            (
                &[process, process, FREE, PAGE, AT, READ],
                svc::INVALID_HANDLE,
            ),
            (&[space, bad, FREE, PAGE, AT, READ], svc::INVALID_HANDLE),
            (&[space, space, FREE, PAGE, AT, READ], svc::INVALID_HANDLE),
            (
                &[space, process, TOO_HIGH, PAGE, AT, READ],
                svc::INVALID_CURRENT_MEMORY,
            ),
            // The space ends at 4 GiB.
            (
                &[space, process, address, PAGE, AT + 4 * GIB, READ],
                svc::INVALID_CURRENT_MEMORY,
            ),
            (
                &[space, process, FREE, PAGE, AT, READ],
                svc::INVALID_CURRENT_MEMORY,
            ),
        ],
    );
}

#[test]
fn devices_can_use_memory() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let heap = new_heap();
        let space = new_space();
        call(SvcId::AttachDeviceAddressSpace, &[HDA, space]).unwrap();
        // The heap starts at a multiple of 2 MiB.
        assert!(heap.is_multiple_of(BLOCK / 2));
        let at = AT + heap % BLOCK;
        let process = THIS_PROCESS;
        let (by_force, aligned, unmap) = (
            SvcId::MapDeviceAddressSpaceByForce,
            SvcId::MapDeviceAddressSpaceAligned,
            SvcId::UnmapDeviceAddressSpace,
        );
        for id in [by_force, aligned, unmap] {
            check_ranges(id, space, FREE);
        }
        for id in [by_force, aligned] {
            let bad = BAD_HANDLE;
            let permission_error = svc::INVALID_NEW_MEMORY_PERMISSION;
            assert_errors(
                id,
                &[
                    (&[bad, bad, heap, PAGE, at, 0], permission_error),
                    (&[bad, bad, heap, PAGE, at, 1 << 17], permission_error),
                    (&[bad, bad, heap, PAGE, at, READ | 4], permission_error),
                    (
                        &[bad, bad, heap, PAGE, at, 1 << 15 | READ],
                        permission_error,
                    ),
                    (
                        &[bad, bad, heap, PAGE, at, 1 << 17 | READ],
                        svc::INVALID_ENUM_VALUE,
                    ),
                    (
                        &[bad, bad, heap, PAGE, at, 1 << 31 | READ],
                        svc::INVALID_ENUM_VALUE,
                    ),
                    // The flag for registers is only refused later.
                    (
                        &[bad, bad, heap, PAGE, at, 1 << 16 | READ],
                        svc::INVALID_HANDLE,
                    ),
                    (
                        &[space, process, heap, PAGE, at, 1 << 16 | READ],
                        svc::INVALID_ENUM_VALUE,
                    ),
                ],
            );
            call(id, &[space, process, heap, HEAP_SIZE, at, READ_WRITE]).unwrap();
            for offset in (0..HEAP_SIZE).step_by(PAGE as usize) {
                let found = translate(mc::SMMU_HDA_ASID, at + offset);
                assert_eq!(found, Some((physical_address(heap + offset), true)));
            }
            // The memory cannot go away while a device uses it.
            let result = call(SvcId::SetHeapSize, &[0, 0]);
            assert_eq!(result, Err(svc::INVALID_CURRENT_MEMORY));
            let wrong = [space, process, heap, PAGE, at + PAGE];
            assert_errors(unmap, &[(&wrong, svc::INVALID_CURRENT_MEMORY)]);
            call(unmap, &[space, process, heap, HEAP_SIZE, at]).unwrap();
            assert_eq!(translate(mc::SMMU_HDA_ASID, at), None);
        }
        for permission in [READ, WRITE] {
            call(by_force, &[space, process, heap, PAGE, at, permission]).unwrap();
            let can_write = permission == WRITE;
            let found = translate(mc::SMMU_HDA_ASID, at);
            assert_eq!(found, Some((physical_address(heap), can_write)));
            call(unmap, &[space, process, heap, PAGE, at]).unwrap();
        }
    });
}

#[test]
fn blocks_have_the_same_place_in_both_ranges() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let heap = new_heap();
        let space = new_space();
        let process = THIS_PROCESS;
        let (by_force, aligned, unmap) = (
            SvcId::MapDeviceAddressSpaceByForce,
            SvcId::MapDeviceAddressSpaceAligned,
            SvcId::UnmapDeviceAddressSpace,
        );
        let at = AT + heap % BLOCK;
        let other = at + PAGE;
        assert_errors(
            aligned,
            &[(
                &[BAD_HANDLE, process, heap, 1, other, 0],
                svc::INVALID_ADDRESS,
            )],
        );
        call(by_force, &[space, process, heap, PAGE, other, READ]).unwrap();
        call(unmap, &[space, process, heap, PAGE, other]).unwrap();
    });
}

#[test]
fn processes_with_32_bits_split_the_addresses() {
    let kernel = Kernel::new();
    kernel.run(BITS_32, || {
        // The outer registers have the size here.
        let create = [0, 4, 0, 0];
        let [space, ..] = call(SvcId::CreateDeviceAddressSpace, &create).unwrap();
        call(SvcId::AttachDeviceAddressSpace, &[HDA, space]).unwrap();
        let heap = new_heap();
        let at = AT + heap % BLOCK;
        let ranges = [space, THIS_PROCESS, heap, 0, PAGE, at, 0, READ];
        for id in [
            SvcId::MapDeviceAddressSpaceByForce,
            SvcId::MapDeviceAddressSpaceAligned,
        ] {
            call(id, &ranges).unwrap();
            let found = translate(mc::SMMU_HDA_ASID, at);
            assert_eq!(found, Some((physical_address(heap), false)));
            call(SvcId::UnmapDeviceAddressSpace, &ranges[..7]).unwrap();
        }
    });
}
