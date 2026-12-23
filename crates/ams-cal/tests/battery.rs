// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_cal::{battery_vendor, battery_version};
use ams_fs::MemoryStorage;
use ams_results::cal;

const LOT: usize = 0x2CE0;
const VERSION: usize = 0x4310;

/// Returns a partition with a lot and a version. The checksums are from upstream's code.
fn partition() -> Vec<u8> {
    let mut data = vec![0; 0x5000];
    data[LOT..][..0x1E].copy_from_slice(b"HAC-A00123456789012345678901-X");
    data[LOT + 0x1E..][..2].copy_from_slice(&LOT_CHECKSUM.to_le_bytes());
    data[VERSION] = 2;
    data[VERSION + 0xE..][..2].copy_from_slice(&VERSION_CHECKSUM.to_le_bytes());
    data
}

const LOT_CHECKSUM: u16 = 0xE183;
const VERSION_CHECKSUM: u16 = 0x3D65;

#[test]
fn reads_what_the_factory_wrote() {
    let mut data = partition();
    let storage = MemoryStorage::new(&mut data[..]);
    assert_eq!(battery_version(&storage), Ok(2));
    assert_eq!(battery_vendor(&storage), Ok(*b"HAC-A001234567890123456\0"));
}

#[test]
fn damaged_blocks_fail() {
    for offset in [LOT, LOT + 0x1D, LOT + 0x1F, VERSION + 5, VERSION + 0xE] {
        let mut data = partition();
        data[offset] ^= 0x10;
        let storage = MemoryStorage::new(&mut data[..]);
        let results = (battery_vendor(&storage), battery_version(&storage));
        let error = cal::CALIBRATION_DATA_CRC_ERROR;
        if offset < VERSION {
            assert_eq!(results.0, Err(error));
            assert!(results.1.is_ok());
        } else {
            assert!(results.0.is_ok());
            assert_eq!(results.1, Err(error));
        }
    }
}
