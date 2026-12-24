// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_results::svc;
use ams_svc::{InfoType, SvcId};

use super::memory::{FREE, LAST_PAGE, PAGE, new_heap};
use super::*;

const READ: u64 = 1;
const READ_WRITE: u64 = 3;

const REGISTERS: u64 = 0;
const UNCACHED: u64 = 1;
const MEMORY: u64 = 2;

/// Where the pool starts that all consoles have, and its size.
const START: u64 = 0x1200_0000;
const SIZE: u64 = 224 << 20;

#[test]
fn a_pool_has_regions() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        assert_errors(
            SvcId::CreateIoPool,
            &[
                (&[0, 1], svc::NOT_FOUND),
                (&[0, 0xFFFF_FFFF], svc::NOT_FOUND),
            ],
        );
        let [pool, ..] = call(SvcId::CreateIoPool, &[0, 0]).unwrap();
        // There is only one pool, so there is only memory for one.
        assert_errors(SvcId::CreateIoPool, &[(&[0, 0], svc::OUT_OF_RESOURCE)]);
        slab::destroy_closed();

        let id = SvcId::CreateIoRegion;
        assert_errors(
            id,
            &[
                (&[0, BAD_HANDLE, START + 1, 0, 9, 9], svc::INVALID_SIZE),
                (&[0, BAD_HANDLE, START + 1, 1, 9, 9], svc::INVALID_SIZE),
                (
                    &[0, BAD_HANDLE, START + 1, PAGE, 9, 9],
                    svc::INVALID_ADDRESS,
                ),
                (
                    &[0, BAD_HANDLE, LAST_PAGE, PAGE, 9, 9],
                    svc::INVALID_MEMORY_REGION,
                ),
                (
                    &[0, BAD_HANDLE, START, PAGE, 3, READ],
                    svc::INVALID_ENUM_VALUE,
                ),
                (
                    &[0, BAD_HANDLE, START, PAGE, MEMORY, 0],
                    svc::INVALID_ENUM_VALUE,
                ),
                (
                    &[0, BAD_HANDLE, START, PAGE, MEMORY, 2],
                    svc::INVALID_ENUM_VALUE,
                ),
                (&[0, BAD_HANDLE, 0, PAGE, MEMORY, READ], svc::INVALID_HANDLE),
                (
                    &[0, THIS_PROCESS, 0, PAGE, MEMORY, READ],
                    svc::INVALID_HANDLE,
                ),
                (
                    &[0, pool, START - PAGE, PAGE, MEMORY, READ],
                    svc::INVALID_MEMORY_REGION,
                ),
                (
                    &[0, pool, START, SIZE + PAGE, MEMORY, READ],
                    svc::INVALID_MEMORY_REGION,
                ),
            ],
        );
        let size = 2 * PAGE;
        let [region, ..] = call(id, &[0, pool, START, size, REGISTERS, READ]).unwrap();
        assert_errors(
            id,
            &[(&[0, pool, START + PAGE, PAGE, UNCACHED, READ], svc::BUSY)],
        );
        slab::destroy_closed();

        let heap = new_heap();
        let (map, unmap) = (SvcId::MapIoRegion, SvcId::UnmapIoRegion);
        for id in [map, unmap] {
            assert_errors(
                id,
                &[
                    (&[BAD_HANDLE, FREE + 1, 0, 9], svc::INVALID_SIZE),
                    (&[BAD_HANDLE, FREE + 1, 1, 9], svc::INVALID_SIZE),
                    (&[BAD_HANDLE, FREE + 1, PAGE, 9], svc::INVALID_ADDRESS),
                    (
                        &[BAD_HANDLE, LAST_PAGE, PAGE, 9],
                        svc::INVALID_CURRENT_MEMORY,
                    ),
                    (&[BAD_HANDLE, heap, PAGE, 9], svc::INVALID_MEMORY_REGION),
                    (&[BAD_HANDLE, TOO_HIGH, PAGE, 9], svc::INVALID_MEMORY_REGION),
                    (&[BAD_HANDLE, FREE, PAGE, READ], svc::INVALID_HANDLE),
                    (&[pool, FREE, PAGE, READ], svc::INVALID_HANDLE),
                    (&[region, FREE, PAGE, READ], svc::INVALID_SIZE),
                ],
            );
        }
        assert_errors(
            map,
            &[
                (
                    &[BAD_HANDLE, FREE, PAGE, 2],
                    svc::INVALID_NEW_MEMORY_PERMISSION,
                ),
                (
                    &[region, FREE, size, READ_WRITE],
                    svc::INVALID_NEW_MEMORY_PERMISSION,
                ),
            ],
        );
        call(map, &[region, FREE, size, READ]).unwrap();
        assert_errors(
            map,
            &[(&[region, FREE + size, size, READ], svc::INVALID_STATE)],
        );
        let mapped = call(SvcId::QueryMemoryMapping, &[0, 0, START + PAGE, PAGE]);
        assert_eq!(mapped.unwrap()[..2], [FREE + PAGE, PAGE]);
        call(unmap, &[region, FREE, size]).unwrap();
    });
}

#[test]
fn regions_have_a_hint_for_their_mapping() {
    let kernel = Kernel::new();
    kernel.run(BITS_64, || {
        let hint = |handle, subtype| {
            let which = InfoType::IO_REGION_HINT.0.into();
            let info = call(SvcId::GetInfo, &[0, which, handle, subtype])?;
            Ok(info[0])
        };
        assert_eq!(hint(BAD_HANDLE, 1), Err(svc::INVALID_COMBINATION));
        assert_eq!(hint(THIS_PROCESS, 0), Err(svc::INVALID_HANDLE));
        let [pool, ..] = call(SvcId::CreateIoPool, &[0, 0]).unwrap();
        assert_eq!(hint(pool, 0), Err(svc::INVALID_HANDLE));
        for (offset, size, expected) in [
            (0x2000, PAGE, 0),
            (0x1_2000, 0x1_0000, 0x2000),
            (0x41_2000, 0x20_0000, 0x1_2000),
        ] {
            let arguments = [0, pool, START + offset, size, REGISTERS, READ];
            let [region, ..] = call(SvcId::CreateIoRegion, &arguments).unwrap();
            assert_eq!(hint(region, 0), Ok(expected));
        }
    });
}
