// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Accesses at every offset around the protected areas of the partitions.
//!
//! The hashes are from upstream's storages, which got the same accesses in the same order.

use std::sync::{Arc, Mutex};

use ams_fs::{MemoryStorage, OperationId, Storage};
use ams_fs_mitm::storage::*;
use ams_results::{Result, fs};

const PARTITION_SIZE: i64 = 0x40_0000;

/// A partition that only takes whole sectors, like the one of the console.
struct Partition(MemoryStorage<Vec<u8>>);

impl Partition {
    fn new() -> Arc<Self> {
        let byte = |index: usize| (index * 13 + (index >> 9) * 5) as u8;
        let bytes = (0..PARTITION_SIZE as usize).map(byte).collect();
        Arc::new(Self(MemoryStorage::new(bytes)))
    }
}

impl Storage for Partition {
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        assert!(offset % 0x200 == 0 && buffer.len().is_multiple_of(0x200));
        self.0.read(offset, buffer)
    }

    fn write(&self, offset: i64, buffer: &[u8]) -> Result {
        assert!(offset % 0x200 == 0 && buffer.len().is_multiple_of(0x200));
        self.0.write(offset, buffer)
    }

    fn flush(&self) -> Result {
        Ok(())
    }

    fn set_size(&self, _size: i64) -> Result {
        Err(fs::NOT_IMPLEMENTED)
    }

    fn size(&self) -> Result<i64> {
        self.0.size()
    }

    fn operate_range(
        &self,
        output: &mut [u8],
        operation: OperationId,
        offset: i64,
        size: i64,
        input: &[u8],
    ) -> Result {
        self.0.operate_range(output, operation, offset, size, input)
    }
}

struct Hash(u64);

impl Hash {
    fn add(&mut self, bytes: &[u8]) {
        for bytes in bytes.chunks(8) {
            let mut word = [0; 8];
            word[..bytes.len()].copy_from_slice(bytes);
            self.0 = (self.0 ^ u64::from_le_bytes(word)).wrapping_mul(0x100_0000_01B3);
        }
    }
}

/// Writes to and reads from ranges that start and end near the bounds.
fn sweep(partition: &Partition, storage: &dyn Storage, bounds: &[i64]) -> Hash {
    let mut points: Vec<i64> = bounds
        .iter()
        .flat_map(|bound| [-0x200, -1, 0, 1, 0x200].map(|near| bound + near))
        .filter(|point| (0..=PARTITION_SIZE).contains(point))
        .collect();
    points.sort_unstable();
    points.dedup();

    let mut hash = Hash(0xCBF2_9CE4_8422_2325);
    let mut operation = 0;
    for (i, &start) in points.iter().enumerate() {
        for (j, &end) in points.iter().enumerate().skip(i + 1) {
            let size = (end - start) as usize;
            if size > 0x4400 && (i + j) % 97 != 0 {
                continue;
            }
            operation += 1;
            let byte = |index: usize| (operation * 31 + index * 7 + (index >> 8)) as u8;
            let bytes: Vec<u8> = (0..size).map(byte).collect();
            storage.write(start, &bytes).unwrap();

            let near = (start - 0x400).max(0)..(end + 0x400).min(PARTITION_SIZE);
            let mut bytes = vec![0; (near.end - near.start) as usize];
            partition.0.read(near.start, &mut bytes).unwrap();
            hash.add(&bytes);
            storage.read(start, &mut bytes[..size]).unwrap();
            hash.add(&bytes[..size]);
        }
    }
    hash
}

const BOOT0_BOUNDS: [i64; 14] = [
    0, 0x210, 0x310, 0x4000, 0x4210, 0x4310, 0x8000, 0xF_8210, 0xF_8310, 0xF_C000, 0x18_0000,
    0x18_4000, 0x38_0000, 0x40_0000,
];

#[test]
fn boot0_keeps_auto_rcm_and_the_key_blobs() {
    for (is_patched, is_ns, expected) in [
        (false, true, 0x6870_036B_41A2_FF97),
        (false, false, 0xE789_C9F7_8211_3D5A),
        (true, true, 0xE789_C9F7_8211_3D5A),
        (true, false, 0x6870_036B_41A2_FF97),
    ] {
        let partition = Partition::new();
        let storage = Boot0Storage::new(partition.clone(), is_patched, is_ns, !is_ns);
        let hash = sweep(&partition, &storage, &BOOT0_BOUNDS);
        assert_eq!(hash.0, expected, "{is_patched} {is_ns}");
    }
}

#[test]
fn boot0_keeps_another_boot_loader() {
    for (is_mariko, is_ns, expected) in [
        (false, true, 0xEAF6_CF38_7F07_E088),
        (false, false, 0x6F1B_D03F_30EE_F948),
        (true, true, 0xF04C_E014_B4A7_D3BC),
        (true, false, 0xFCD7_E748_B000_A7FC),
    ] {
        let partition = Partition::new();
        let storage = CustomPublicKeyBoot0Storage::new(partition.clone(), is_mariko, is_ns);
        let hash = sweep(&partition, &storage, &BOOT0_BOUNDS);
        assert_eq!(hash.0, expected, "{is_mariko} {is_ns}");
    }
}

#[test]
fn another_boot_loader_is_known_by_its_key_in_both_configurations() {
    let key: [u8; PUBLIC_KEY_SIZE] = std::array::from_fn(|index| 255 - index as u8);
    for (is_mariko, offset) in [(false, 0x210), (true, 0x10)] {
        for (first, second) in [(false, false), (false, true), (true, false), (true, true)] {
            let mut bytes = vec![0; 0x8000];
            for (has_key, bct) in [(first, 0), (second, 0x4000)] {
                if has_key {
                    bytes[bct + offset..][..key.len()].copy_from_slice(&key);
                }
            }
            let storage = MemoryStorage::new(bytes);
            let is_custom = |is_mariko| has_custom_public_key(&storage, is_mariko, &key);
            assert_eq!(is_custom(is_mariko), Ok(first && second));
            assert_eq!(is_custom(!is_mariko), Ok(false));
        }
    }
    let too_short = MemoryStorage::new([0; 0x200]);
    assert!(has_custom_public_key(&too_short, false, &key).is_err());
}

struct Fake {
    blank: Mutex<Vec<u8>>,
    backup: Mutex<Vec<u8>>,
}

fn copy_from(bytes: &Mutex<Vec<u8>>, offset: i64, buffer: &mut [u8]) -> Result {
    buffer.copy_from_slice(&bytes.lock().unwrap()[offset as usize..][..buffer.len()]);
    Ok(())
}

fn copy_to(bytes: &Mutex<Vec<u8>>, offset: i64, buffer: &[u8]) -> Result {
    bytes.lock().unwrap()[offset as usize..][..buffer.len()].copy_from_slice(buffer);
    Ok(())
}

impl FakeCalibration for &Fake {
    fn read_blank(&self, offset: i64, buffer: &mut [u8]) -> Result {
        copy_from(&self.blank, offset, buffer)
    }

    fn write_blank(&self, offset: i64, buffer: &[u8]) -> Result {
        copy_to(&self.blank, offset, buffer)
    }

    fn read_secure_backup(&self, offset: i64, buffer: &mut [u8]) -> Result {
        copy_from(&self.backup, offset - SECURE_BACKUP.start, buffer)
    }

    fn write_secure_backup(&self, offset: i64, buffer: &[u8]) -> Result {
        copy_to(&self.backup, offset - SECURE_BACKUP.start, buffer)
    }
}

impl Fake {
    fn new() -> Self {
        Self {
            blank: Mutex::new(vec![0x11; 0x8000]),
            backup: Mutex::new(vec![0x22; 0xC000]),
        }
    }
}

#[test]
fn clients_see_the_fake_calibration_data() {
    const BOUNDS: [i64; 7] = [
        0, 0x4000, 0x8000, 0x30_0000, 0x30_4000, 0x30_C000, 0x40_0000,
    ];
    for (is_blank, expected) in [
        (false, 0x73A8_D3CB_0088_96A1),
        (true, 0x6E77_D368_746E_91AB),
    ] {
        let partition = Partition::new();
        let fake = Fake::new();
        let storage = CalibrationBinaryStorage::new(partition.clone(), &fake, is_blank, true);
        let mut hash = sweep(&partition, &storage, &BOUNDS);
        hash.add(&fake.blank.lock().unwrap());
        hash.add(&fake.backup.lock().unwrap());
        assert_eq!(hash.0, expected, "{is_blank}");
    }
}

#[test]
fn calibration_data_can_only_be_written_with_permission() {
    let partition = Partition::new();
    let fake = Fake::new();
    let storage = CalibrationBinaryStorage::new(partition, &fake, true, false);
    for offset in [-1, 0, 0x7FFF, 0x8000, 0x30_0000, 0x30_C000] {
        let result = storage.write(offset, &[0]);
        assert_eq!(result, Err(fs::UNSUPPORTED_OPERATION.into()));
        assert_eq!(storage.write(offset, &[]), Ok(()));
    }
}

#[test]
fn ranges_outside_of_the_partition_are_errors() {
    let partition = Partition::new();
    let fake = Fake::new();
    let storages: [&dyn Storage; 3] = [
        &Boot0Storage::new(partition.clone(), false, true, false),
        &CustomPublicKeyBoot0Storage::new(partition.clone(), false, true),
        &CalibrationBinaryStorage::new(partition.clone(), &fake, true, true),
    ];
    for storage in storages {
        for offset in [i64::MIN, -0x200, -1, PARTITION_SIZE + 0x200, i64::MAX] {
            assert!(storage.read(offset, &mut [0; 2]).is_err());
            assert_eq!(storage.read(offset, &mut []), Ok(()));
            assert_eq!(storage.write(offset, &[]), Ok(()));
        }
        assert_eq!(storage.write(-1, &[0; 2]), Err(fs::INVALID_OFFSET));
        assert_eq!(storage.write(i64::MAX, &[0; 2]), Err(fs::OUT_OF_RANGE));
        assert_eq!(storage.size(), Ok(PARTITION_SIZE));
    }
}
