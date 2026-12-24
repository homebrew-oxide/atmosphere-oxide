// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Reads and writes single storages, and compares with the same work on a whole buffer.

mod common;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use ams_crypto::Hmac;
use ams_fs::{BufferManager, HashSalt, MemoryStorage, OperationId, Storage, SubStorage};
use ams_fssystem::buffers::FileSystemBufferManager;
use ams_fssystem::*;
use ams_results::{Error, Result, fs};
use ams_svc_user::simulation;
use common::*;

type Memory = Arc<MemoryStorage<Vec<u8>>>;

fn run(test: impl FnOnce()) {
    initialize_pool();
    simulation::run(test);
}

fn memory(size: usize) -> Memory {
    Arc::new(MemoryStorage::new(vec![0; size]))
}

fn content(storage: &dyn Storage) -> Vec<u8> {
    let mut content = vec![0; storage.size().unwrap() as usize];
    storage.read(0, &mut content).unwrap();
    content
}

/// Reads and writes random ranges, and does the same with `expected`.
fn access_randomly(
    storage: &dyn Storage,
    expected: &mut [u8],
    alignment: usize,
    count: usize,
    random: &mut Random,
) {
    for index in 0..count {
        let start = random.below(expected.len()) / alignment * alignment;
        let limit = [0x20, 0x300, 0x5000, 0x4_0000][random.below(4)];
        let size = align_up(1 + random.below(limit), alignment).min(expected.len() - start);
        let expected = &mut expected[start..start + size];
        if random.below(2) == 0 {
            let data = random.bytes(size);
            storage.write(start as i64, &data).unwrap();
            expected.copy_from_slice(&data);
        } else {
            let mut output = vec![0xAA; size];
            storage.read(start as i64, &mut output).unwrap();
            assert!(
                output == expected,
                "access {index}, {size:#x} at {start:#x}"
            );
        }
    }
}

const KEYS: [AesKey; 2] = [*b"key for the data", *b"key for tweaks.."];

#[test]
fn counter_mode() {
    run(|| {
        let base = memory(0xC010);
        let key = KEYS[0];
        let upper_iv = NcaAesCtrUpperIv {
            generation: 1,
            secure_value: 2,
        };
        let iv = aes_ctr_iv(upper_iv.value(), 0x4000);
        let storage = AesCtrStorage::new(base.clone(), &key, iv);
        let error = fs::INVALID_ARGUMENT;
        assert!(error.contains(storage.read(8, &mut [0; 16]).unwrap_err()));
        assert!(error.contains(storage.write(0, &[0; 17]).unwrap_err()));

        // The base has zeros, so the storage has them encrypted.
        let mut random = Random(21);
        let mut expected = vec![0; 0xC010];
        crypt_ctr(&mut expected, &key, upper_iv, 0x4000);
        access_randomly(&storage, &mut expected, 16, 60, &mut random);
        let storage = AlignmentMatchingStorage::<_, 16>::new(storage);
        access_randomly(&storage, &mut expected, 1, 60, &mut random);
        check_content(&storage, &expected, &mut random);
        crypt_ctr(&mut expected, &key, upper_iv, 0x4000);
        assert!(content(&base) == expected);
    });
}

#[test]
fn xts_mode() {
    run(|| {
        let mut random = Random(22);
        for alignment in [0x10, 0x200] {
            let base = memory(0x6000);
            let cipher = SoftwareXts::new(&KEYS[0], &KEYS[1]);
            let storage = AesXtsStorage::new(base.clone(), cipher, aes_xts_iv(0x600, 0x200), 0x200);
            let mut expected = random.bytes(0x6000);
            storage.write(0, &expected).unwrap();
            access_randomly(&storage, &mut expected, alignment, 60, &mut random);
            let storage = AlignmentMatchingStorageInBulkRead::new(storage, alignment);
            access_randomly(&storage, &mut expected, 1, 60, &mut random);
            check_content(&storage, &expected, &mut random);
            encrypt_xts(&mut expected, &KEYS, 0x600);
            assert!(content(&base) == expected);
        }
    });
}

#[test]
fn hashes_in_memory() {
    run(|| {
        const BLOCK: usize = 0x1000;
        let mut random = Random(23);
        let mut expected = random.content(0x2_3456);
        let hashes: Vec<u8> = expected.chunks(BLOCK).flat_map(sha256).collect();
        let base: Memory = Arc::new(MemoryStorage::new(expected.clone()));
        let new = |master_hash: &Hash, block_size: usize| {
            HierarchicalSha256Storage::new(
                master_hash,
                shared(hashes.clone()),
                base.clone(),
                block_size,
                vec![0; hashes.len()],
                HashAlgorithm::Sha2,
            )
        };
        let master_hash = sha256(&hashes);
        for (master_hash, block_size, error) in [
            (
                &[0; 32],
                BLOCK,
                fs::HIERARCHICAL_SHA256_HASH_VERIFICATION_FAILED,
            ),
            (
                &master_hash,
                0x1001,
                fs::INVALID_HIERARCHICAL_SHA256_BLOCK_SIZE,
            ),
            (&master_hash, 16, fs::INVALID_HIERARCHICAL_SHA256_BLOCK_SIZE),
            (
                &master_hash,
                0x100,
                fs::HIERARCHICAL_SHA256_BASE_STORAGE_TOO_LARGE,
            ),
        ] {
            assert_eq!(new(master_hash, block_size).unwrap_err(), error);
        }

        let storage =
            AlignmentMatchingStoragePooledBuffer::new(new(&master_hash, BLOCK).unwrap(), BLOCK);
        check_content(&storage, &expected, &mut random);
        access_randomly(&storage, &mut expected, 1, 300, &mut random);
        assert!(content(&storage) == expected);
        assert!(content(&base) == expected);

        base.write(0x5432, &[expected[0x5432] ^ 1]).unwrap();
        let mut buffer = [1; 0x40];
        storage.read(0x4FC0, &mut buffer).unwrap();
        assert_eq!(
            storage.read(0x5000, &mut buffer),
            Err(fs::HIERARCHICAL_SHA256_HASH_VERIFICATION_FAILED)
        );
        // Writing the whole block makes it valid again.
        storage.write(0x5000, &expected[0x5000..0x6000]).unwrap();
        assert!(content(&storage) == expected);
    });
}

/// Fails with an error as long as there is one, and counts what goes through.
struct Unreliable {
    base: Memory,
    error: Mutex<Option<Error>>,
    reads: AtomicUsize,
    writes: AtomicUsize,
}

impl Unreliable {
    fn new(size: usize) -> Arc<Self> {
        Arc::new(Self {
            base: memory(size),
            error: Mutex::default(),
            reads: AtomicUsize::new(0),
            writes: AtomicUsize::new(0),
        })
    }

    fn fail_with(&self, error: impl Into<Option<Error>>) {
        *self.error.lock().unwrap() = error.into();
    }

    fn check(&self) -> Result {
        self.error.lock().unwrap().map_or(Ok(()), Err)
    }
}

impl Storage for Unreliable {
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        self.check()?;
        self.reads.fetch_add(1, Relaxed);
        self.base.read(offset, buffer)
    }

    fn write(&self, offset: i64, buffer: &[u8]) -> Result {
        self.check()?;
        self.writes.fetch_add(1, Relaxed);
        self.base.write(offset, buffer)
    }

    fn flush(&self) -> Result {
        self.check()
    }

    fn set_size(&self, size: i64) -> Result {
        self.base.set_size(size)
    }

    fn size(&self) -> Result<i64> {
        self.base.size()
    }

    fn operate_range(
        &self,
        _output: &mut [u8],
        operation: OperationId,
        offset: i64,
        size: i64,
        _input: &[u8],
    ) -> Result {
        self.check()?;
        match operation {
            OperationId::FILL_ZERO => self.base.write(offset, &vec![0; size as usize]),
            OperationId::DESTROY_SIGNATURE => self.base.write(offset, &vec![0xDD; size as usize]),
            _ => Ok(()),
        }
    }
}

/// A buffer manager with so little memory that caches lose their blocks.
fn small_buffer_manager() -> Arc<dyn BufferManager> {
    Arc::new(FileSystemBufferManager::new(64, leak(0x8_0000), 0x1000, None).unwrap())
}

fn block_cache_settings(data_size: usize, block_size: usize) -> BlockCacheSettings {
    BlockCacheSettings {
        data_size: data_size as i64,
        block_size,
        max_cache_count: 8,
        buffer_level: 1,
        keeps_burst_mode: false,
        is_writable: true,
    }
}

#[test]
fn cached_blocks() {
    run(|| {
        const SIZE: usize = 0x3_0000;
        let mut random = Random(24);
        let managers = [buffer_manager(), small_buffer_manager()];
        for (manager, block_size, keeps_burst_mode) in [
            (&managers[0], 0x4000, false),
            (&managers[0], 0x200, true),
            (&managers[1], 0x1000, true),
            (&managers[1], 0x4000, false),
        ] {
            let free_size = manager.total_allocatable_size();
            let base = memory(SIZE);
            let settings = BlockCacheSettings {
                keeps_burst_mode,
                ..block_cache_settings(SIZE, block_size)
            };
            let storage =
                BlockCacheBufferedStorage::new(base.clone(), manager.clone(), &settings).unwrap();
            assert_eq!(storage.keeps_burst_mode(), keeps_burst_mode);
            let mut expected = vec![0; SIZE];
            for _ in 0..2 {
                access_randomly(&storage, &mut expected, 1, 150, &mut random);
                storage.commit().unwrap();
                assert!(content(&base) == expected, "commit writes everything");
            }

            // Without a commit, dropping the storage writes the blocks.
            access_randomly(&storage, &mut expected, 1, 50, &mut random);
            drop(storage);
            assert!(content(&base) == expected);
            assert_eq!(manager.total_allocatable_size(), free_size);
        }
    });
}

#[test]
fn cached_blocks_and_operations() {
    run(|| {
        const SIZE: usize = 0x2_0000;
        const BLOCK: usize = 0x1000;
        let base = Unreliable::new(SIZE);
        let new = |settings: BlockCacheSettings| {
            BlockCacheBufferedStorage::new(base.clone(), buffer_manager(), &settings).unwrap()
        };
        let settings = block_cache_settings(SIZE, BLOCK);
        let storage = new(settings);
        let mut byte = [0];

        storage.write(0x1800, &[1; 0x10]).unwrap();
        assert_eq!(
            base.writes.load(Relaxed),
            0,
            "the block is only in the cache"
        );
        let reads = base.reads.load(Relaxed);
        storage.read(0x1808, &mut byte).unwrap();
        assert_eq!((byte, base.reads.load(Relaxed)), ([1], reads));
        storage.rollback().unwrap();
        storage.read(0x1808, &mut byte).unwrap();
        assert_eq!(byte, [0]);

        // Whole blocks go to the storage below, and the others are changed in place.
        let fill =
            |operation, offset, size| storage.operate_range(&mut [], operation, offset, size, &[]);
        storage.write(0, &[7; SIZE]).unwrap();
        fill(OperationId::FILL_ZERO, 0x1100, 0x2200).unwrap();
        let mut expected = vec![7; SIZE];
        expected[0x1100..0x3300].fill(0);
        assert!(content(&storage) == expected);
        fill(OperationId::FILL_ZERO, 0x5010, 0x20).unwrap();
        expected[0x5010..0x5030].fill(0);
        assert!(content(&storage) == expected);
        fill(OperationId::DESTROY_SIGNATURE, 0x7100, 0x2000).unwrap();
        expected[0x8000..0x9000].fill(0xDD);
        assert!(content(&storage) == expected);
        assert_eq!(
            fill(OperationId::FILL_ZERO, SIZE as i64, 1),
            Err(fs::INVALID_OFFSET)
        );
        assert_eq!(fill(OperationId::FILL_ZERO, 0, -1), Err(fs::INVALID_SIZE));
        assert_eq!(
            storage.invalidate(0, i64::MAX),
            Err(fs::UNSUPPORTED_OPERATE_RANGE_FOR_WRITABLE_BLOCK_CACHE_BUFFERED_STORAGE)
        );
        assert_eq!(
            storage.set_size(0),
            Err(fs::UNSUPPORTED_SET_SIZE_FOR_BLOCK_CACHE_BUFFERED_STORAGE)
        );
        assert_eq!(
            storage.read(SIZE as i64, &mut byte),
            Err(fs::INVALID_OFFSET)
        );
        assert_eq!(storage.write(-1, &byte), Err(fs::INVALID_OFFSET));

        // After an error, nobody knows what is in the blocks.
        storage.write(0x4000, &[9]).unwrap();
        base.fail_with(fs::OUT_OF_RANGE);
        assert_eq!(storage.flush(), Err(fs::OUT_OF_RANGE));
        base.fail_with(None);
        for result in [
            storage.read(0, &mut byte),
            storage.write(0, &byte),
            storage.commit(),
            storage.rollback(),
            storage.flush(),
        ] {
            assert_eq!(result, Err(fs::OUT_OF_RANGE));
        }
        drop(storage);

        // Only corrupted data can be read again after an invalidation.
        for (error, is_forgotten) in [
            (fs::OUT_OF_RANGE, false),
            (fs::NON_REAL_DATA_VERIFICATION_FAILED, true),
        ] {
            let storage = new(BlockCacheSettings {
                is_writable: false,
                ..settings
            });
            // Reads that begin or end inside of a block do not remember an error.
            base.fail_with(error);
            assert_eq!(storage.read(0, &mut byte), Err(error));
            base.fail_with(None);
            storage.read(0, &mut byte).unwrap();
            base.fail_with(error);
            assert_eq!(storage.read(0x2000, &mut [0; BLOCK]), Err(error));
            base.fail_with(None);
            assert_eq!(storage.read(0, &mut byte), Err(error));
            storage.invalidate(0, i64::MAX).unwrap();
            assert_eq!(storage.read(0, &mut byte).is_ok(), is_forgotten);
        }
    });
}

/// The layers of a writable hierarchy.
struct Hierarchy {
    information: IntegrityInformation,
    master_hash: Memory,
    layers: Vec<Memory>,
}

impl Hierarchy {
    fn new(block_orders: &[i32], data_size: usize) -> Self {
        let block_sizes: Vec<i64> = block_orders.iter().map(|order| 1 << order).collect();
        let sizes = IntegritySizes::new(&block_sizes, data_size as i64);
        assert_eq!(sizes.control_size, 0xC0);
        let mut information = IntegrityInformation {
            max_layers: block_orders.len() as u32 + 1,
            seed: HashSalt([0x5A; 32]),
            ..Default::default()
        };
        let layer_sizes: Vec<_> = sizes.layered_hash_sizes[..block_orders.len() - 1]
            .iter()
            .copied()
            .chain([data_size as i64])
            .collect();
        for ((level, &size), &order) in information
            .levels
            .iter_mut()
            .zip(&layer_sizes)
            .zip(block_orders)
        {
            level.size = size;
            level.block_order = order;
        }
        Self {
            information,
            master_hash: memory(sizes.master_hash_size as usize),
            layers: layer_sizes
                .iter()
                .map(|&size| memory(size as usize))
                .collect(),
        }
    }

    fn open(
        &self,
        has_salt: bool,
        allows_cleared_blocks: bool,
    ) -> HierarchicalIntegrityVerificationStorage {
        let whole = |memory: &Memory| {
            let storage: SharedStorage = memory.clone();
            SubStorage::new(storage, 0, memory.size().unwrap())
        };
        let storages: Vec<_> = self.layers.iter().map(whole).collect();
        let settings = HierarchicalIntegritySettings {
            algorithm: HashAlgorithm::Sha2,
            has_salt,
            cache: IntegrityCacheSettings {
                max_data_count: 8,
                max_hash_count: 4,
                buffer_level: 1,
            },
            is_writable: true,
            allows_cleared_blocks,
            read_semaphore: None,
            write_semaphore: None,
        };
        HierarchicalIntegrityVerificationStorage::new(
            &self.information,
            whole(&self.master_hash),
            &storages,
            &BufferManagerSet::from_one(&buffer_manager()),
            settings,
        )
        .unwrap()
    }
}

/// Calculates the hash of a written block, like a save file has it.
fn salted_hash(layer_key: &[u8], seed: &[u8], block: &[u8]) -> Hash {
    let salt = Hmac::<ams_crypto::Sha256>::mac(layer_key, seed);
    let mut hash = sha256(&[&salt[..], block].concat());
    hash[31] |= 0x80;
    hash
}

#[test]
fn writable_hierarchy() {
    run(|| {
        const SIZE: usize = 0x3_2345;
        let mut random = Random(25);
        for (orders, has_salt) in [
            (&[9, 9, 9, 12][..], true),
            (&[14, 14, 14, 14], false),
            (&[12, 12], true),
            (&[14], false),
        ] {
            let hierarchy = Hierarchy::new(orders, SIZE);
            let mut expected = vec![0; SIZE];
            // Blocks that nobody has written are zero.
            hierarchy
                .layers
                .last()
                .unwrap()
                .write(0, &[1; SIZE])
                .unwrap();
            let storage = hierarchy.open(has_salt, false);
            assert!(content(&storage) == expected);
            access_randomly(&storage, &mut expected, 1, 200, &mut random);
            assert!(content(&storage) == expected);
            storage.commit().unwrap();
            let storage = hierarchy.open(has_salt, false);
            assert!(content(&storage) == expected);

            storage
                .operate_range(&mut [], OperationId::FILL_ZERO, 0x9123, 0x1_0077, &[])
                .unwrap();
            expected[0x9123..0x9123 + 0x1_0077].fill(0);
            assert!(content(&storage) == expected);
            drop(storage);
            let storage = hierarchy.open(has_salt, false);
            assert!(content(&storage) == expected);

            storage.write(0x100, &[0x77; 0x10]).unwrap();
            storage.rollback().unwrap();
            assert!(content(&storage) == expected);
        }

        // The hashes are those that other implementations calculate.
        let hierarchy = Hierarchy::new(&[12, 12], 0x2000);
        let storage = hierarchy.open(true, false);
        let data = random.bytes(0x2000);
        storage.write(0, &data).unwrap();
        storage.commit().unwrap();
        let seed = [0x5A; 32];
        let l1_key = b"HierarchicalIntegrityVerificationStorage::L1\0";
        let hashes = content(&hierarchy.layers[0]);
        assert_eq!(hashes[..32], salted_hash(l1_key, &seed, &data[..0x1000]));
        assert_eq!(hashes[32..64], salted_hash(l1_key, &seed, &data[0x1000..]));
        let master_key = b"HierarchicalIntegrityVerificationStorage::Master\0";
        assert_eq!(
            content(&hierarchy.master_hash),
            salted_hash(master_key, &seed, &hashes)
        );
    });
}

#[test]
fn damaged_hierarchy() {
    run(|| {
        const SIZE: usize = 0x1_0000;
        let hierarchy = Hierarchy::new(&[12, 12, 12], SIZE);
        let storage = hierarchy.open(true, false);
        storage.write(0, &[3; SIZE]).unwrap();
        storage.commit().unwrap();
        drop(storage);

        let read = |allows_cleared_blocks: bool| {
            let mut buffer = [1; 0x10];
            let storage = hierarchy.open(true, allows_cleared_blocks);
            storage.read(0x2100, &mut buffer).map(|()| buffer[0])
        };
        let damage = |storage: &Memory, offset: i64, bytes: &[u8]| {
            let mut previous = vec![0; bytes.len()];
            storage.read(offset, &mut previous).unwrap();
            storage.write(offset, bytes).unwrap();
            previous
        };
        let [l1, l2, data] = &hierarchy.layers[..] else {
            unreachable!();
        };
        assert_eq!(read(false), Ok(3));

        let previous = damage(data, 0x2FFF, &[0]);
        assert_eq!(
            read(false),
            Err(fs::UNCLEARED_REAL_DATA_VERIFICATION_FAILED)
        );
        assert_eq!(read(true), Ok(0));
        damage(data, 0x2FFF, &previous);
        for layer in [l1, l2, &hierarchy.master_hash] {
            let previous = damage(layer, 0x10, &[0]);
            assert_eq!(read(false), Err(fs::NON_REAL_DATA_VERIFICATION_FAILED));
            damage(layer, 0x10, &previous);
        }
        // A hash without the highest bit must be zero.
        let previous = damage(&hierarchy.master_hash, 31, &[1]);
        assert_eq!(read(false), Err(fs::INVALID_ZERO_HASH));
        damage(&hierarchy.master_hash, 31, &previous);
        assert_eq!(read(false), Ok(3));

        // Nobody can read blocks without a signature, until they are written.
        let storage = hierarchy.open(true, false);
        storage
            .operate_range(&mut [], OperationId::DESTROY_SIGNATURE, 0x2000, 0x1000, &[])
            .unwrap();
        storage.commit().unwrap();
        assert_eq!(
            read(false),
            Err(fs::UNCLEARED_REAL_DATA_VERIFICATION_FAILED)
        );
        storage.write(0x2000, &[4; 0x1000]).unwrap();
        storage.commit().unwrap();
        assert_eq!(read(false), Ok(4));
        assert_eq!(
            storage.set_size(0),
            Err(fs::UNSUPPORTED_SET_SIZE_FOR_HIERARCHICAL_INTEGRITY_VERIFICATION_STORAGE)
        );

        let mut information = hierarchy.information;
        for max_layers in [0, 1, 8, u32::MAX] {
            information.max_layers = max_layers;
            assert_eq!(
                information.levels(),
                Err(fs::INVALID_HIERARCHICAL_INTEGRITY_VERIFICATION_LAYER_COUNT)
            );
        }
    });
}

#[test]
fn headers_of_hierarchies() {
    let meta = IntegrityMetaInformation {
        magic: IntegrityMetaInformation::MAGIC,
        version: IntegrityMetaInformation::VERSION,
        master_hash_size: 0x20,
        information: Hierarchy::new(&[14, 14], 0x8000).information,
    };
    let storage = memory(0x200);
    storage.write(0, bytemuck::bytes_of(&meta)).unwrap();
    assert_eq!(IntegrityMetaInformation::read(&storage), Ok(meta));

    let changed = IntegrityMetaInformation {
        master_hash_size: 0x40,
        ..meta
    };
    changed.replace_in(&storage).unwrap();
    assert_eq!(IntegrityMetaInformation::read(&storage), Ok(changed));
    // Reading only looks at the major version, replacing at all of it.
    let minor = IntegrityMetaInformation {
        version: 0x0002_0001,
        ..meta
    };
    assert_eq!(minor.replace_in(&storage), Err(fs::UNSUPPORTED_VERSION));
    storage.write(0, bytemuck::bytes_of(&minor)).unwrap();
    assert_eq!(IntegrityMetaInformation::read(&storage), Ok(minor));
    assert_eq!(meta.replace_in(&storage), Err(fs::UNSUPPORTED_VERSION));
    storage.write(4, &0x0001_0000u32.to_le_bytes()).unwrap();
    assert_eq!(
        IntegrityMetaInformation::read(&storage),
        Err(fs::UNSUPPORTED_VERSION)
    );
    storage.write(0, b"IVFD").unwrap();
    assert_eq!(
        IntegrityMetaInformation::read(&storage),
        Err(fs::INCORRECT_INTEGRITY_VERIFICATION_MAGIC)
    );
    assert_eq!(
        IntegrityMetaInformation::read(&memory(0xBF)),
        Err(fs::INVALID_SIZE)
    );

    let sizes = IntegritySizes::new(&[0x4000; 6], 0x1234_5678);
    assert_eq!(
        sizes.layered_hash_sizes,
        [0x4000, 0x4000, 0x4000, 0x4000, 0x9_4000]
    );
    assert_eq!(sizes.master_hash_size, 0x20);
}

#[test]
fn switches() {
    run(|| {
        let (first, second) = (memory(0x1000), memory(0x1000));
        let is_first = Arc::new(AtomicBool::new(true));
        let storage = SwitchStorage::new(first.clone(), second.clone(), {
            let is_first = is_first.clone();
            move || is_first.load(Relaxed)
        });
        storage.write(0, &[1; 0x1000]).unwrap();
        is_first.store(false, Relaxed);
        storage.write(0, &[2; 0x1000]).unwrap();
        assert_eq!(content(&storage)[0], 2);
        is_first.store(true, Relaxed);
        assert_eq!(content(&storage)[0], 1);

        let region = Region {
            offset: 0x400,
            size: 0x200,
        };
        let storage = RegionSwitchStorage::new(first.clone(), second.clone(), region);
        let mut expected = [[2; 0x400], [1; 0x400], [2; 0x400], [2; 0x400]].concat();
        expected[0x600..0x800].fill(2);
        check_content(&storage, &expected, &mut Random(26));
        access_randomly(&storage, &mut expected, 1, 100, &mut Random(27));
        assert!(content(&storage) == expected);
        assert!(content(&first)[0x400..0x600] == expected[0x400..0x600]);
        assert!(content(&second)[..0x400] == expected[..0x400]);
        storage.query_range(0, 0x1000).unwrap();
        assert_eq!(
            storage.operate_range(&mut [], OperationId::FILL_ZERO, 0, 1, &[]),
            Err(fs::UNSUPPORTED_OPERATE_RANGE_FOR_REGION_SWITCH_STORAGE)
        );
    });
}
