// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Layers of hashes, up to a master hash.

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;

use ams_crypto::Hmac;
use ams_fs::{BufferManager, HashSalt, MemoryStorage, OperationId, Storage, SubStorage, try_arc};
use ams_os::Semaphore;
use ams_results::{Result, fs};
use ams_util::TimeSpan;
use bytemuck::{Pod, Zeroable};

use crate::block_cache_buffered::{BlockCacheBufferedStorage, BlockCacheSettings};
use crate::hash::{HASH_SIZE, Hash, HashAlgorithm, Sha256};
use crate::integrity_verification::{IntegritySettings, IntegrityVerificationStorage};
use crate::util::align_up;
use crate::{PooledBuffer, SharedStorage};

pub const INTEGRITY_MIN_LAYER_COUNT: usize = 2;
pub const INTEGRITY_MAX_LAYER_COUNT: usize = 7;
#[doc(alias = "IntegrityLayerCountSave")]
pub const INTEGRITY_LAYER_COUNT_SAVE: usize = 5;
#[doc(alias = "IntegrityLayerCountSaveDataMeta")]
pub const INTEGRITY_LAYER_COUNT_SAVE_DATA_META: usize = 4;
#[doc(alias = "IntegrityLayerCountRomFs")]
pub const INTEGRITY_LAYER_COUNT_ROM_FS: usize = 7;
#[doc(alias = "IntegrityHashLayerBlockSize")]
pub const INTEGRITY_HASH_LAYER_BLOCK_SIZE: usize = 16 << 10;

/// Where a layer is.
#[doc(alias = "HierarchicalIntegrityVerificationLevelInformation")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C, packed(4))]
pub struct IntegrityLevelInformation {
    pub offset: i64,
    pub size: i64,
    /// The binary logarithm of the size of a block.
    pub block_order: i32,
    pub reserved: [u8; 4],
}

const _: () = assert!(size_of::<IntegrityLevelInformation>() == 0x18);
const _: () = assert!(align_of::<IntegrityLevelInformation>() == 4);

impl IntegrityLevelInformation {
    /// Returns the size of a block if it can have a hash and fits into a buffer.
    pub fn block_size(&self) -> Option<i64> {
        let size = 1i64.checked_shl(self.block_order.try_into().ok()?)?;
        (HASH_SIZE as i64..=PooledBuffer::MAX_SIZE as i64)
            .contains(&size)
            .then_some(size)
    }
}

/// All layers of a hierarchy.
#[doc(alias = "HierarchicalIntegrityVerificationInformation")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct IntegrityInformation {
    /// The number of layers with the master hash and the data.
    pub max_layers: u32,
    /// The layers without the master hash.
    #[doc(alias = "info")]
    pub levels: [IntegrityLevelInformation; INTEGRITY_MAX_LAYER_COUNT - 1],
    pub seed: HashSalt,
}

impl IntegrityInformation {
    /// Returns the layers that are there, or an error if their number, their sizes or their blocks
    /// are impossible.
    pub fn levels(&self) -> Result<&[IntegrityLevelInformation]> {
        let count = (self.max_layers as usize).wrapping_sub(1);
        let levels = self.levels.get(..count).filter(|levels| {
            levels.iter().all(|level| {
                let block_size = level.block_size();
                level.size >= 0
                    && block_size.is_some_and(|block_size| align_up(level.size, block_size) >= 0)
            })
        });
        match levels {
            Some(levels) if !levels.is_empty() => Ok(levels),
            _ => Err(fs::INVALID_HIERARCHICAL_INTEGRITY_VERIFICATION_LAYER_COUNT),
        }
    }

    fn data_level(&self) -> Result<&IntegrityLevelInformation> {
        let levels = self.levels()?;
        Ok(&levels[levels.len() - 1])
    }

    /// Returns the size of everything before the data.
    #[doc(alias = "GetLayeredHashSize")]
    pub fn layered_hash_size(&self) -> Result<i64> {
        self.data_offset()
    }

    #[doc(alias = "GetDataOffset")]
    pub fn data_offset(&self) -> Result<i64> {
        Ok(self.data_level()?.offset)
    }

    #[doc(alias = "GetDataSize")]
    pub fn data_size(&self) -> Result<i64> {
        Ok(self.data_level()?.size)
    }
}

/// The header of a hierarchy.
#[doc(alias = "HierarchicalIntegrityVerificationMetaInformation")]
#[doc(alias = "HierarchicalIntegrityVerificationStorageControlArea")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct IntegrityMetaInformation {
    pub magic: u32,
    pub version: u32,
    pub master_hash_size: u32,
    #[doc(alias = "level_hash_info")]
    pub information: IntegrityInformation,
}

const _: () = assert!(size_of::<IntegrityMetaInformation>() == 0xC0);

impl IntegrityMetaInformation {
    #[doc(alias = "IntegrityVerificationStorageMagic")]
    pub const MAGIC: u32 = u32::from_le_bytes(*b"IVFC");
    #[doc(alias = "IntegrityVerificationStorageVersion")]
    pub const VERSION: u32 = 0x0002_0000;
    #[doc(alias = "IntegrityVerificationStorageVersionMask")]
    pub const VERSION_MASK: u32 = 0xFFFF_0000;

    fn read_unchecked(storage: &impl Storage) -> Result<Self> {
        if storage.size()? < size_of::<Self>() as i64 {
            return Err(fs::INVALID_SIZE);
        }
        let mut meta = Self::zeroed();
        storage.read(0, bytemuck::bytes_of_mut(&mut meta))?;
        if meta.magic != Self::MAGIC {
            return Err(fs::INCORRECT_INTEGRITY_VERIFICATION_MAGIC);
        }
        Ok(meta)
    }

    #[doc(alias = "Initialize")]
    pub fn read(storage: &impl Storage) -> Result<Self> {
        let meta = Self::read_unchecked(storage)?;
        if (meta.version ^ Self::VERSION) & Self::VERSION_MASK != 0 {
            return Err(fs::UNSUPPORTED_VERSION);
        }
        Ok(meta)
    }

    /// Replaces the header in `storage`, which must have one of the same version.
    #[doc(alias = "Expand")]
    pub fn replace_in(&self, storage: &impl Storage) -> Result {
        let previous = Self::read_unchecked(storage)?;
        if previous.magic != self.magic {
            return Err(fs::INCORRECT_INTEGRITY_VERIFICATION_MAGIC);
        }
        if previous.version != Self::VERSION || previous.version != self.version {
            return Err(fs::UNSUPPORTED_VERSION);
        }
        storage.write(0, bytemuck::bytes_of(self))?;
        storage.flush()
    }
}

/// How large the parts of a hierarchy are.
#[doc(alias = "HierarchicalIntegrityVerificationSizeSet")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IntegritySizes {
    pub control_size: i64,
    pub master_hash_size: i64,
    /// The sizes of the layers between the master hash and the data. Those that are not there have 0.
    pub layered_hash_sizes: [i64; INTEGRITY_MAX_LAYER_COUNT - 2],
}

impl IntegritySizes {
    /// Calculates the sizes from the block sizes of all layers after the master hash.
    ///
    /// # Panics
    ///
    /// Panics if there are no layers or too many, or if the size of a block is not a power of two.
    #[doc(alias("QuerySize", "InputParam"))]
    pub fn new(block_sizes: &[i64], data_size: i64) -> Self {
        assert!((1..INTEGRITY_MAX_LAYER_COUNT).contains(&block_sizes.len()));
        assert!(block_sizes.iter().all(|&size| size.count_ones() == 1));
        let mut sizes = Self {
            control_size: size_of::<IntegrityMetaInformation>() as i64,
            ..Self::default()
        };
        let data_level = block_sizes.len() - 1;
        let mut size = align_up(data_size, block_sizes[data_level]);
        for level in (0..data_level).rev() {
            let hashes_size = size / block_sizes[level + 1] * HASH_SIZE as i64;
            size = align_up(hashes_size, block_sizes[level]);
            sizes.layered_hash_sizes[level] = size;
        }
        sizes.master_hash_size = size / block_sizes[0] * HASH_SIZE as i64;
        sizes
    }
}

/// The buffer managers for the layers after the master hash.
#[doc(alias = "FileSystemBufferManagerSet")]
#[derive(Clone)]
pub struct BufferManagerSet(pub [Arc<dyn BufferManager>; INTEGRITY_MAX_LAYER_COUNT]);

impl BufferManagerSet {
    /// Uses one manager for all layers.
    pub fn from_one(manager: &Arc<dyn BufferManager>) -> Self {
        Self(core::array::from_fn(|_| manager.clone()))
    }
}

impl fmt::Debug for BufferManagerSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BufferManagerSet").finish_non_exhaustive()
    }
}

/// How much the layers of a hierarchy cache.
#[derive(Clone, Copy, Debug)]
pub struct IntegrityCacheSettings {
    #[doc(alias = "max_data_cache_entries")]
    pub max_data_count: usize,
    #[doc(alias = "max_hash_cache_entries")]
    pub max_hash_count: usize,
    /// The level of the buffers with data.
    pub buffer_level: i32,
}

/// How a [`HierarchicalIntegrityVerificationStorage`] works.
#[derive(Clone, Debug)]
pub struct HierarchicalIntegritySettings {
    pub algorithm: HashAlgorithm,
    /// Whether the hashes depend on the seed of the hierarchy.
    #[doc(alias = "hash_salt_enabled")]
    pub has_salt: bool,
    pub cache: IntegrityCacheSettings,
    pub is_writable: bool,
    #[doc(alias = "allow_cleared_blocks")]
    pub allows_cleared_blocks: bool,
    /// Limit how many threads use the storage at once.
    pub read_semaphore: Option<Arc<Semaphore>>,
    pub write_semaphore: Option<Arc<Semaphore>>,
}

const ACCESS_COUNT_MAX: u32 = 5;
const ACCESS_TIMEOUT: TimeSpan = TimeSpan::from_millis(10);

/// Limit the accesses to all hierarchies together.
static READ_SEMAPHORE: Semaphore = Semaphore::new(ACCESS_COUNT_MAX, ACCESS_COUNT_MAX);
static WRITE_SEMAPHORE: Semaphore = Semaphore::new(ACCESS_COUNT_MAX, ACCESS_COUNT_MAX);

/// Goes back to the semaphore when it is dropped.
struct Permit<'a>(&'a Semaphore);

impl<'a> Permit<'a> {
    fn acquire(semaphore: &'a Semaphore) -> Self {
        semaphore.acquire();
        Self(semaphore)
    }

    fn acquire_timeout(semaphore: &'a Semaphore, timeout: TimeSpan) -> Option<Self> {
        // A permit that nobody uses would release the semaphore.
        semaphore.acquire_timeout(timeout).then(|| Self(semaphore))
    }
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        self.0.release(1);
    }
}

/// The keys of the salts for the layers. They have a zero at the end.
#[doc(alias = "KeyArray")]
const SALT_KEYS: [&[u8]; INTEGRITY_MAX_LAYER_COUNT - 1] = [
    b"HierarchicalIntegrityVerificationStorage::Master\0",
    b"HierarchicalIntegrityVerificationStorage::L1\0",
    b"HierarchicalIntegrityVerificationStorage::L2\0",
    b"HierarchicalIntegrityVerificationStorage::L3\0",
    b"HierarchicalIntegrityVerificationStorage::L4\0",
    b"HierarchicalIntegrityVerificationStorage::L5\0",
];

type Layer = BlockCacheBufferedStorage<
    IntegrityVerificationStorage<SubStorage<SharedStorage>, SubStorage<SharedStorage>>,
>;

/// A storage whose hashes have hashes themselves, up to a master hash.
///
/// Every layer has a cache, so that reads only check what is not in memory.
pub struct HierarchicalIntegrityVerificationStorage {
    /// The layer behind the master hash is the first one, the data the last one. Every layer owns the
    /// one before it, so that it can still write back its cache when it is dropped.
    layers: Vec<Arc<Layer>>,
    data_block_size: i64,
    data_size: i64,
    read_semaphore: Option<Arc<Semaphore>>,
    write_semaphore: Option<Arc<Semaphore>>,
}

impl HierarchicalIntegrityVerificationStorage {
    /// `storages` has the layers after the master hash, the data is the last one.
    ///
    /// # Errors
    ///
    /// [`INVALID_HIERARCHICAL_INTEGRITY_VERIFICATION_LAYER_COUNT`](fs::INVALID_HIERARCHICAL_INTEGRITY_VERIFICATION_LAYER_COUNT)
    /// if the information cannot be right, or if a storage is missing.
    #[doc(alias("Initialize", "HierarchicalStorageInformation"))]
    pub fn new(
        information: &IntegrityInformation,
        master_hash: SubStorage<SharedStorage>,
        storages: &[SubStorage<SharedStorage>],
        managers: &BufferManagerSet,
        settings: HierarchicalIntegritySettings,
    ) -> Result<Self> {
        let levels = information.levels()?;
        if storages.len() != levels.len() {
            return Err(fs::INVALID_HIERARCHICAL_INTEGRITY_VERIFICATION_LAYER_COUNT);
        }
        let mut layers: Vec<Arc<Layer>> = Vec::new();
        layers
            .try_reserve_exact(levels.len())
            .map_err(|_| fs::ALLOCATION_MEMORY_FAILED_MAKE_UNIQUE)?;
        let mut hashes = master_hash;
        let mut hash_block_size = HASH_SIZE as i64;
        for (index, (level, storage)) in levels.iter().zip(storages).enumerate() {
            let block_size = level
                .block_size()
                .expect("the sizes of the blocks were checked");
            let is_data = index == levels.len() - 1;
            let salt = settings
                .has_salt
                .then(|| HashSalt(Hmac::<Sha256>::mac(SALT_KEYS[index], &information.seed.0)));
            let verification = IntegrityVerificationStorage::new(
                hashes,
                storage.clone(),
                IntegritySettings {
                    block_size,
                    hash_block_size,
                    algorithm: settings.algorithm,
                    salt,
                    is_real_data: is_data,
                    is_writable: settings.is_writable,
                    allows_cleared_blocks: settings.allows_cleared_blocks,
                },
            );
            let cache_settings = BlockCacheSettings {
                data_size: level.size,
                block_size: block_size as usize,
                max_cache_count: match is_data {
                    true => settings.cache.max_data_count,
                    false => settings.cache.max_hash_count,
                },
                buffer_level: match is_data {
                    true => settings.cache.buffer_level,
                    false => 0x10 + index as i32,
                },
                keeps_burst_mode: is_data,
                is_writable: settings.is_writable,
            };
            let manager = managers.0[index].clone();
            let layer = try_arc(
                BlockCacheBufferedStorage::new(verification, manager, &cache_settings)?,
                fs::ALLOCATION_MEMORY_FAILED_MAKE_UNIQUE,
            )?;
            hashes = SubStorage::new(layer.clone(), 0, level.size);
            hash_block_size = block_size;
            layers.push(layer);
        }
        Ok(Self {
            layers,
            data_block_size: hash_block_size,
            data_size: information.data_size()?,
            read_semaphore: settings.read_semaphore,
            write_semaphore: settings.write_semaphore,
        })
    }

    /// Returns the level that the buffers of the data have by default.
    #[doc(alias = "GetDefaultDataCacheBufferLevel")]
    pub const fn default_data_cache_buffer_level(max_layers: u32) -> i32 {
        (max_layers as i32).wrapping_add(16 - 2)
    }

    fn data(&self) -> &Layer {
        &self.layers[self.layers.len() - 1]
    }

    /// Returns the size of the blocks that the last layer of hashes protects.
    #[doc(alias = "GetL1HashVerificationBlockSize")]
    pub const fn l1_hash_verification_block_size(&self) -> i64 {
        self.data_block_size
    }

    /// Returns the start of the last layer of hashes, with one byte for every block of the data. There
    /// is none if the master hash protects the data.
    #[doc(alias = "GetL1HashStorage")]
    pub fn l1_hash_storage(&self) -> Option<SubStorage<SharedStorage>> {
        let index = self.layers.len().checked_sub(2)?;
        let storage: SharedStorage = self.layers[index].clone();
        let block_count = align_up(self.data_size, self.data_block_size) / self.data_block_size;
        Some(SubStorage::new(storage, 0, block_count))
    }

    /// Waits for the semaphores, and writes back the caches if that takes long.
    fn acquire<'a>(
        &self,
        semaphore: Option<&'a Semaphore>,
        shared: &'static Semaphore,
    ) -> Result<(Option<Permit<'a>>, Permit<'static>)> {
        let permit = semaphore.map(Permit::acquire);
        if let Some(shared) = Permit::acquire_timeout(shared, ACCESS_TIMEOUT) {
            return Ok((permit, shared));
        }
        self.layers
            .iter()
            .rev()
            .try_for_each(|layer| layer.flush())?;
        Ok((permit, Permit::acquire(shared)))
    }

    /// Writes back the caches of all layers.
    pub fn commit(&self) -> Result {
        self.layers
            .iter()
            .rev()
            .try_for_each(|layer| layer.commit())
    }

    /// Drops the caches of all layers.
    #[doc(alias = "OnRollback")]
    pub fn rollback(&self) -> Result {
        self.layers
            .iter()
            .rev()
            .try_for_each(|layer| layer.rollback())
    }
}

impl fmt::Debug for HierarchicalIntegrityVerificationStorage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HierarchicalIntegrityVerificationStorage")
            .field("layers", &self.layers)
            .finish_non_exhaustive()
    }
}

impl Storage for HierarchicalIntegrityVerificationStorage {
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        if buffer.is_empty() {
            return Ok(());
        }
        let _permits = self.acquire(self.read_semaphore.as_deref(), &READ_SEMAPHORE)?;
        self.data().read(offset, buffer)
    }

    fn write(&self, offset: i64, buffer: &[u8]) -> Result {
        if buffer.is_empty() {
            return Ok(());
        }
        let _permits = self.acquire(self.write_semaphore.as_deref(), &WRITE_SEMAPHORE)?;
        self.data().write(offset, buffer)
    }

    /// Does nothing. [`commit`](Self::commit) writes back the caches.
    fn flush(&self) -> Result {
        Ok(())
    }

    fn set_size(&self, _size: i64) -> Result {
        Err(fs::UNSUPPORTED_SET_SIZE_FOR_HIERARCHICAL_INTEGRITY_VERIFICATION_STORAGE)
    }

    fn size(&self) -> Result<i64> {
        Ok(self.data_size)
    }

    fn operate_range(
        &self,
        output: &mut [u8],
        operation: OperationId,
        offset: i64,
        size: i64,
        input: &[u8],
    ) -> Result {
        match operation {
            OperationId::FILL_ZERO
            | OperationId::DESTROY_SIGNATURE
            | OperationId::INVALIDATE
            | OperationId::QUERY_RANGE => self
                .data()
                .operate_range(output, operation, offset, size, input),
            _ => Err(fs::UNSUPPORTED_OPERATE_RANGE_FOR_HIERARCHICAL_INTEGRITY_VERIFICATION_STORAGE),
        }
    }
}

/// A read-only hierarchy with its master hash in memory.
#[derive(Debug)]
pub struct IntegrityRomFsStorage(HierarchicalIntegrityVerificationStorage);

impl IntegrityRomFsStorage {
    /// `storages` has the layers after the master hash, the data is the last one.
    #[doc(alias = "Initialize")]
    pub fn new(
        information: &IntegrityInformation,
        master_hash: Hash,
        storages: &[SubStorage<SharedStorage>],
        manager: &Arc<dyn BufferManager>,
        cache: IntegrityCacheSettings,
        algorithm: HashAlgorithm,
    ) -> Result<Self> {
        let master_hash = try_arc(
            MemoryStorage::new(master_hash),
            fs::ALLOCATION_MEMORY_FAILED_IN_INTEGRITY_ROM_FS_STORAGE_A,
        )?;
        let settings = HierarchicalIntegritySettings {
            algorithm,
            has_salt: false,
            cache,
            is_writable: false,
            allows_cleared_blocks: false,
            read_semaphore: None,
            write_semaphore: None,
        };
        HierarchicalIntegrityVerificationStorage::new(
            information,
            SubStorage::new(master_hash, 0, HASH_SIZE as i64),
            storages,
            &BufferManagerSet::from_one(manager),
            settings,
        )
        .map(Self)
    }

    pub fn commit(&self) -> Result {
        self.0.commit()
    }
}

impl Storage for IntegrityRomFsStorage {
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        self.0.read(offset, buffer)
    }

    fn write(&self, offset: i64, buffer: &[u8]) -> Result {
        self.0.write(offset, buffer)
    }

    fn flush(&self) -> Result {
        self.0.flush()
    }

    fn set_size(&self, _size: i64) -> Result {
        Err(fs::UNSUPPORTED_SET_SIZE_FOR_INTEGRITY_ROM_FS_STORAGE)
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
