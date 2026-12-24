// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Opens the sections of an archive.
//!
//! A section has layers. From the bottom to the top these are: the holes, the encryption, the changes
//! of an update to its original, the hashes, the compression. Most sections only have some of them.

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;

use ams_fs::{
    BufferManager, MemoryStorage, SpeedEmulationMode, Storage, SubStorage, check_access_range,
    try_arc, try_buffer,
};
use ams_results::{Error, Result, fs};
use bytemuck::Zeroable;

use crate::aes_ctr::{AesCtrKey, AesCtrStorage, AesCtrStorageExternal, aes_ctr_iv};
use crate::aes_ctr_counter_extended::{AesCtrCounterExtendedStorage, AesCtrDecryptor};
use crate::aes_xts::{AesXtsStorage, SoftwareXts, aes_xts_iv};
use crate::alignment_matching::{AlignmentMatchingStorage, AlignmentMatchingStoragePooledBuffer};
use crate::asynchronous_access::{AsynchronousAccessSplitter, DefaultAsynchronousAccessSplitter};
use crate::bucket_tree::{BucketTree, BucketTreeHeader, Entry};
use crate::compressed::{CompressedStorage, CompressedStorageSettings};
use crate::hash::HashAlgorithm;
use crate::hierarchical_integrity::{
    HierarchicalIntegrityVerificationStorage, INTEGRITY_MAX_LAYER_COUNT, INTEGRITY_MIN_LAYER_COUNT,
    IntegrityCacheSettings, IntegrityRomFsStorage,
};
use crate::hierarchical_sha256::HierarchicalSha256Storage;
use crate::indirect::IndirectStorage;
use crate::nca_header::{
    NcaAesCtrUpperIv, NcaCompressionInfo, NcaDecryptionKey, NcaEncryptionType, NcaFsHeader,
    NcaHashType, NcaHeader, NcaHierarchicalSha256Data, NcaIntegrityMetaInfo, NcaMetaDataHashData,
    NcaMetaDataHashDataInfo, NcaMetaDataHashType, NcaPatchInfo,
};
use crate::nca_reader::{NcaFsHeaderReader, NcaReader};
use crate::read_only_block_cache::ReadOnlyBlockCacheStorage;
use crate::sparse::SparseStorage;
use crate::switch::{Region, RegionSwitchStorage, SwitchStorage};
use crate::util::{align_up, is_aligned};
use crate::{BufferedStorage, PooledBuffer, SharedStorage, speed_emulation_mode};

/// A range of a [`SharedStorage`].
pub type SharedSubStorage = SubStorage<SharedStorage>;
/// The layer with the holes.
pub type NcaSparseStorage = SparseStorage<SharedSubStorage, SharedSubStorage>;
/// The encryption with a table of counters.
pub type NcaAesCtrExStorage = AesCtrCounterExtendedStorage<SharedSubStorage, SharedSubStorage>;
/// The layer with the changes of an update.
pub type NcaIndirectStorage = IndirectStorage<SharedSubStorage, SharedSubStorage, SharedSubStorage>;
/// The compressed layer.
pub type NcaCompressedStorage = CompressedStorage<SharedSubStorage, SharedSubStorage>;

/// The size of the nodes of all tables.
const NODE_SIZE: usize = 16 << 10;
const CTR_BLOCK_SIZE: usize = NcaHeader::CTR_BLOCK_SIZE;
const XTS_BLOCK_SIZE: usize = NcaHeader::XTS_BLOCK_SIZE;

/// The sizes of a [`BufferedStorage`].
#[derive(Clone, Copy)]
struct Cache {
    block_size: usize,
    count: usize,
    is_bulk_read_enabled: bool,
}

#[doc(alias("AesCtrExTableCacheBlockSize", "AesCtrExTableCacheCount"))]
const AES_CTR_EX_TABLE_CACHE: Cache = Cache {
    block_size: NODE_SIZE,
    count: 8,
    is_bulk_read_enabled: false,
};
#[doc(alias("IndirectTableCacheBlockSize", "IndirectTableCacheCount"))]
const INDIRECT_TABLE_CACHE: Cache = Cache {
    block_size: NODE_SIZE,
    count: 8,
    is_bulk_read_enabled: false,
};
#[doc(alias("IndirectDataCacheBlockSize", "IndirectDataCacheCount"))]
const INDIRECT_DATA_CACHE: Cache = Cache {
    block_size: 32 << 10,
    count: 16,
    is_bulk_read_enabled: true,
};
#[doc(alias("SparseTableCacheBlockSize", "SparseTableCacheCount"))]
const SPARSE_TABLE_CACHE: Cache = Cache {
    block_size: NODE_SIZE,
    count: 4,
    is_bulk_read_enabled: false,
};
#[doc(alias("AesCtrStorageCacheBlockSize", "AesCtrStorageCacheCount"))]
const AES_CTR_STORAGE_CACHE: Cache = Cache {
    block_size: 0x200,
    count: 9,
    is_bulk_read_enabled: true,
};

const COMPRESSED_STORAGE_SETTINGS: CompressedStorageSettings = CompressedStorageSettings {
    block_size_max: 64 << 10,
    continuous_reading_size_max: 640 << 10,
    cache_block_size: 16 << 10,
    cache_physical_size_min: 16 << 10,
    max_cache_count: 32,
};

/// The layers of a section, and how to open it.
#[doc(alias = "NcaFileSystemDriver::StorageContext")]
#[derive(Clone, Default)]
pub struct NcaStorageContext {
    /// Leaves out the hashes and the compression.
    pub open_raw_storage: bool,
    /// The original of an update if the driver has no archive with it.
    pub external_original_storage: Option<SharedStorage>,

    pub body_substorage: Option<SharedStorage>,
    pub current_sparse_storage: Option<Arc<NcaSparseStorage>>,
    pub sparse_storage_meta_storage: Option<SharedStorage>,
    pub sparse_layer_info_storage: Option<SharedStorage>,
    pub original_sparse_storage: Option<Arc<NcaSparseStorage>>,
    pub aes_ctr_ex_storage_meta_storage: Option<SharedStorage>,
    pub aes_ctr_ex_storage_data_storage: Option<SharedStorage>,
    pub aes_ctr_ex_storage: Option<Arc<NcaAesCtrExStorage>>,
    pub indirect_storage_meta_storage: Option<SharedStorage>,
    pub indirect_storage: Option<Arc<NcaIndirectStorage>>,
    pub fs_data_storage: Option<SharedStorage>,
    pub compressed_storage_meta_storage: Option<SharedStorage>,
    pub compressed_storage: Option<Arc<NcaCompressedStorage>>,
    pub patch_layer_info_storage: Option<SharedStorage>,
}

impl fmt::Debug for NcaStorageContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NcaStorageContext")
            .field("open_raw_storage", &self.open_raw_storage)
            .field("current_sparse_storage", &self.current_sparse_storage)
            .field("aes_ctr_ex_storage", &self.aes_ctr_ex_storage)
            .field("indirect_storage", &self.indirect_storage)
            .field("compressed_storage", &self.compressed_storage)
            .finish_non_exhaustive()
    }
}

/// A section that is open.
#[derive(Clone)]
pub struct NcaStorage {
    pub storage: SharedStorage,
    pub splitter: Arc<dyn AsynchronousAccessSplitter>,
    pub header_reader: NcaFsHeaderReader,
}

impl fmt::Debug for NcaStorage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NcaStorage")
            .field("header_reader", &self.header_reader)
            .finish_non_exhaustive()
    }
}

/// Returns whether hardware decrypts, which is too fast for some modes.
#[doc(alias = "IsUsingHwAesCtrForSpeedEmulation")]
fn uses_hardware_aes() -> bool {
    matches!(
        speed_emulation_mode(),
        SpeedEmulationMode::NONE | SpeedEmulationMode::SLOWER
    )
}

fn share<S: Storage>(storage: S) -> Result<Arc<S>> {
    try_arc(storage, fs::ALLOCATION_MEMORY_FAILED_ALLOCATE_SHARED)
}

/// Returns a range of a storage. The caller has checked that it is one.
fn share_range(base: SharedStorage, offset: i64, size: i64) -> Result<SharedStorage> {
    Ok(share(SubStorage::new(base, offset, size))?)
}

/// Returns `error` if a range is not inside of a storage with `storage_size` bytes.
fn check_range(offset: i64, size: i64, storage_size: i64, error: Error) -> Result {
    check_access_range(offset, size, storage_size).map_err(|_| error)
}

/// Opens the table that begins at the start of `meta`.
fn open_table<E: Entry>(
    meta: &SharedStorage,
    header: &BucketTreeHeader,
) -> Result<BucketTree<E, SharedSubStorage>> {
    let count = header.entry_count;
    let node_storage_size = BucketTree::<E, SharedSubStorage>::node_storage_size(NODE_SIZE, count);
    let entry_storage_size =
        BucketTree::<E, SharedSubStorage>::entry_storage_size(NODE_SIZE, count);
    BucketTree::new(
        SubStorage::new(meta.clone(), 0, node_storage_size),
        SubStorage::new(meta.clone(), node_storage_size, entry_storage_size),
        NODE_SIZE,
        count,
    )
}

/// Returns `error` if a table does not fit into `size` bytes.
fn check_table_size<E: Entry>(header: &BucketTreeHeader, size: i64, error: Error) -> Result {
    let count = header.entry_count;
    let table_size = BucketTree::<E, SharedSubStorage>::node_storage_size(NODE_SIZE, count)
        + BucketTree::<E, SharedSubStorage>::entry_storage_size(NODE_SIZE, count);
    match table_size <= size {
        true => Ok(()),
        false => Err(error),
    }
}

/// Opens the sections of an archive.
#[derive(Clone)]
pub struct NcaFileSystemDriver {
    /// The archive that an update changes.
    original_reader: Option<Arc<NcaReader>>,
    reader: Arc<NcaReader>,
    buffer_manager: Arc<dyn BufferManager>,
}

impl fmt::Debug for NcaFileSystemDriver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NcaFileSystemDriver")
            .field("original_reader", &self.original_reader)
            .field("reader", &self.reader)
            .finish_non_exhaustive()
    }
}

impl NcaFileSystemDriver {
    pub const fn new(reader: Arc<NcaReader>, buffer_manager: Arc<dyn BufferManager>) -> Self {
        Self {
            original_reader: None,
            reader,
            buffer_manager,
        }
    }

    /// Makes a driver for an update. Data that has not changed comes from the original archive.
    pub const fn with_original(
        original_reader: Arc<NcaReader>,
        reader: Arc<NcaReader>,
        buffer_manager: Arc<dyn BufferManager>,
    ) -> Self {
        Self {
            original_reader: Some(original_reader),
            reader,
            buffer_manager,
        }
    }

    #[doc(alias = "OpenStorage")]
    pub fn open_storage(&self, fs_index: usize) -> Result<NcaStorage> {
        self.open_storage_with_context(fs_index, &mut NcaStorageContext::default())
    }

    /// Opens a section, and leaves its layers in `context`.
    ///
    /// # Errors
    ///
    /// [`PARTITION_NOT_FOUND`](fs::PARTITION_NOT_FOUND) if there is no such section.
    #[doc(alias = "OpenStorageWithContext")]
    pub fn open_storage_with_context(
        &self,
        fs_index: usize,
        context: &mut NcaStorageContext,
    ) -> Result<NcaStorage> {
        if !self.reader.has_fs_info(fs_index) {
            return Err(fs::PARTITION_NOT_FOUND);
        }
        let header_reader = NcaFsHeaderReader::new(&self.reader, fs_index)?;
        let storage = self.open_storage_impl(&header_reader, context)?;
        let splitter: Arc<dyn AsynchronousAccessSplitter> = match &context.compressed_storage {
            Some(storage) => storage.clone(),
            None => try_arc(
                DefaultAsynchronousAccessSplitter,
                fs::ALLOCATION_MEMORY_FAILED_ALLOCATE_SHARED,
            )?,
        };
        Ok(NcaStorage {
            storage,
            splitter,
            header_reader,
        })
    }

    fn open_storage_impl(
        &self,
        header_reader: &NcaFsHeaderReader,
        context: &mut NcaStorageContext,
    ) -> Result<SharedStorage> {
        let header = header_reader.header();
        let fs_index = header_reader.fs_index();
        let fs_offset = self.reader.fs_offset(fs_index);
        let mut storage: SharedStorage;
        if header.has_sparse_layer() {
            let sparse_storage = self.create_sparse_storage(header_reader, context)?;
            context.current_sparse_storage = Some(sparse_storage.clone());
            storage = sparse_storage;
        } else {
            storage = self.create_body_storage(fs_index)?;
            context.body_substorage = Some(storage.clone());
        }

        let patch_info = &header.patch_info;
        let mut patch_meta = None;
        if header.has_patch_meta_hash_layer() {
            if header.meta_data_hash_type != NcaMetaDataHashType::HIERARCHICAL_INTEGRITY {
                return Err(fs::ROM_NCA_INVALID_PATCH_META_DATA_HASH_TYPE);
            }
            patch_meta = Some(self.create_patch_meta_storage(
                storage.clone(),
                fs_offset,
                header,
                &mut context.patch_layer_info_storage,
            )?);
        }
        let (aes_ctr_ex_meta, indirect_meta) = patch_meta.unzip();

        if patch_info.has_aes_ctr_ex_table() {
            let meta = match aes_ctr_ex_meta {
                Some(meta) => meta,
                None => self.create_aes_ctr_ex_meta_storage(storage.clone(), fs_offset, header)?,
            };
            storage = self.create_aes_ctr_ex_storage(
                storage,
                &meta,
                fs_offset,
                header,
                &mut context.aes_ctr_ex_storage,
            )?;
            context.aes_ctr_ex_storage_meta_storage = Some(meta);
            context.aes_ctr_ex_storage_data_storage = Some(storage.clone());
        } else {
            let upper_iv = header.aes_ctr_upper_iv;
            storage = match header.encryption_type {
                NcaEncryptionType::NONE => storage,
                NcaEncryptionType::AES_XTS => self.create_aes_xts_storage(storage, fs_offset)?,
                NcaEncryptionType::AES_CTR => {
                    self.create_aes_ctr_storage(storage, fs_offset, upper_iv)?
                }
                NcaEncryptionType::AES_CTR_SKIP_LAYER_HASH => {
                    let decrypted =
                        self.create_aes_ctr_storage(storage.clone(), fs_offset, upper_iv)?;
                    create_region_switch_storage(header, storage, decrypted)?
                }
                _ => return Err(fs::INVALID_NCA_FS_HEADER_ENCRYPTION_TYPE),
            };
        }
        context.fs_data_storage = Some(storage.clone());

        if patch_info.has_indirect_table() {
            let meta = match indirect_meta {
                Some(meta) => meta,
                None => self.create_indirect_meta_storage(storage.clone(), patch_info)?,
            };
            context.indirect_storage_meta_storage = Some(meta.clone());
            let original = self.open_original_storage(fs_index, context)?;
            let indirect_storage =
                self.create_indirect_storage(storage, original, &meta, patch_info)?;
            context.indirect_storage = Some(indirect_storage.clone());
            storage = indirect_storage;
        }

        // The holes read as zeros here, so the hashes of the whole section would not match.
        if header.has_sparse_layer() || context.open_raw_storage {
            return Ok(storage);
        }
        self.create_storage_by_raw_storage(header_reader, storage, context)
    }

    /// Adds the hashes and the compression to a storage without them.
    #[doc(alias = "CreateStorageByRawStorage")]
    pub fn create_storage_by_raw_storage(
        &self,
        header_reader: &NcaFsHeaderReader,
        raw_storage: SharedStorage,
        context: &mut NcaStorageContext,
    ) -> Result<SharedStorage> {
        let header = header_reader.header();
        let storage = match header.hash_type {
            NcaHashType::HIERARCHICAL_SHA256 => {
                create_sha256_storage(raw_storage, &header.hash_data.hierarchical_sha256())?
            }
            NcaHashType::HIERARCHICAL_INTEGRITY => {
                let meta_info = header.hash_data.integrity();
                let max_layers = meta_info.meta.information.max_layers;
                let cache = IntegrityCacheSettings {
                    max_data_count: 24,
                    max_hash_count: 8,
                    buffer_level:
                        HierarchicalIntegrityVerificationStorage::default_data_cache_buffer_level(
                            max_layers,
                        ),
                };
                self.create_integrity_storage(raw_storage, &meta_info, 0, cache)?
            }
            _ => return Err(fs::INVALID_NCA_FS_HEADER_HASH_TYPE),
        };
        if !header.has_compression_layer() {
            return Ok(storage);
        }
        let storage = self.create_compressed_storage(
            storage,
            &header.compression_info,
            &mut context.compressed_storage_meta_storage,
        )?;
        context.compressed_storage = Some(storage.clone());
        Ok(storage)
    }

    /// Returns the storage whose data an update has not changed. Without one it is empty.
    fn open_original_storage(
        &self,
        fs_index: usize,
        context: &mut NcaStorageContext,
    ) -> Result<SharedStorage> {
        match &self.original_reader {
            Some(reader) if reader.has_fs_info(fs_index) => {
                let driver = Self::new(reader.clone(), self.buffer_manager.clone());
                let header_reader = NcaFsHeaderReader::new(reader, fs_index)?;
                driver.open_storage_as_original(&header_reader, context)
            }
            _ => match &context.external_original_storage {
                Some(storage) => Ok(storage.clone()),
                None => Ok(share(MemoryStorage::new([0u8; 0]))?),
            },
        }
    }

    #[doc(alias = "OpenIndirectableStorageAsOriginal")]
    fn open_storage_as_original(
        &self,
        header_reader: &NcaFsHeaderReader,
        context: &mut NcaStorageContext,
    ) -> Result<SharedStorage> {
        let header = header_reader.header();
        let fs_index = header_reader.fs_index();
        let fs_offset = self.reader.fs_offset(fs_index);
        let storage: SharedStorage = if header.has_sparse_layer() {
            let sparse_storage = self.create_sparse_storage(header_reader, context)?;
            context.original_sparse_storage = Some(sparse_storage.clone());
            sparse_storage
        } else {
            self.create_body_storage(fs_index)?
        };
        match header.encryption_type {
            NcaEncryptionType::NONE => Ok(storage),
            NcaEncryptionType::AES_XTS => self.create_aes_xts_storage(storage, fs_offset),
            NcaEncryptionType::AES_CTR => {
                let storage = self.create_buffered_storage(storage, AES_CTR_STORAGE_CACHE)?;
                self.create_aes_ctr_storage(storage, fs_offset, header.aes_ctr_upper_iv)
            }
            _ => Err(fs::INVALID_NCA_FS_HEADER_ENCRYPTION_TYPE),
        }
    }

    /// Returns the data of a section as it is in the archive.
    fn create_body_storage(&self, fs_index: usize) -> Result<SharedStorage> {
        let offset = self.reader.fs_offset(fs_index);
        let size = self.reader.fs_end_offset(fs_index) - offset;
        if size <= 0 {
            return Err(fs::INVALID_NCA_HEADER);
        }
        self.create_body_sub_storage(offset, size)
    }

    #[doc(alias = "SharedNcaBodyStorage")]
    fn create_body_sub_storage(&self, offset: i64, size: i64) -> Result<SharedStorage> {
        let body = self.reader.body_storage();
        let error = fs::NCA_BASE_STORAGE_OUT_OF_RANGE_B;
        check_range(offset, size, body.size()?, error)?;
        share_range(body.clone(), offset, size)
    }

    fn create_buffered_storage(&self, base: SharedStorage, cache: Cache) -> Result<SharedStorage> {
        let manager = self.buffer_manager.clone();
        let mut storage = BufferedStorage::new(base, manager, cache.block_size, cache.count)?;
        if cache.is_bulk_read_enabled {
            storage.enable_bulk_read();
        }
        Ok(share(storage)?)
    }

    /// Decrypts a storage that begins at `offset` in the archive.
    fn create_aes_ctr_storage(
        &self,
        base: SharedStorage,
        offset: i64,
        upper_iv: NcaAesCtrUpperIv,
    ) -> Result<SharedStorage> {
        let iv = aes_ctr_iv(upper_iv.value(), offset);
        let external = |base, key| {
            let crypto = self.reader.crypto().clone();
            AesCtrStorageExternal::new(base, crypto, key, iv)
        };
        if let Some(key) = self.reader.external_decryption_key() {
            let storage = external(base, AesCtrKey::External(*key));
            return Ok(share(AlignmentMatchingStorage::<_, CTR_BLOCK_SIZE>::new(
                storage,
            ))?);
        }
        let key = self.reader.decryption_key(NcaDecryptionKey::AesCtr);
        let software = AesCtrStorage::new(base.clone(), key, iv);
        let Some(key) = self.hardware_key() else {
            return Ok(share(AlignmentMatchingStorage::<_, CTR_BLOCK_SIZE>::new(
                software,
            ))?);
        };
        let storage = SwitchStorage::new(external(base, key), software, uses_hardware_aes);
        Ok(share(AlignmentMatchingStorage::<_, CTR_BLOCK_SIZE>::new(
            storage,
        ))?)
    }

    /// Returns the key from the key area if hardware should use it.
    fn hardware_key(&self) -> Option<AesCtrKey> {
        let reader = &self.reader;
        let is_available = reader.has_internal_decryption_key_for_aes_hw()
            && !reader.is_software_aes_prioritized();
        is_available.then(|| AesCtrKey::Internal {
            encrypted_key: *reader.decryption_key(NcaDecryptionKey::AesCtrHw),
            key_index: reader.header().key_index,
            key_generation: reader.key_generation(),
        })
    }

    /// Decrypts a storage that begins at `offset` in the archive.
    fn create_aes_xts_storage(&self, base: SharedStorage, offset: i64) -> Result<SharedStorage> {
        let cipher = SoftwareXts::new(
            self.reader.decryption_key(NcaDecryptionKey::AesXts1),
            self.reader.decryption_key(NcaDecryptionKey::AesXts2),
        );
        let iv = aes_xts_iv(offset, XTS_BLOCK_SIZE);
        let storage = AesXtsStorage::new(base, cipher, iv, XTS_BLOCK_SIZE);
        Ok(share(AlignmentMatchingStorage::<_, XTS_BLOCK_SIZE>::new(
            storage,
        ))?)
    }

    /// Opens the layer with the holes, and leaves its table in `context`.
    #[doc(alias("CreateSparseStorageWithVerification", "CreateSparseStorageCore"))]
    fn create_sparse_storage(
        &self,
        header_reader: &NcaFsHeaderReader,
        context: &mut NcaStorageContext,
    ) -> Result<Arc<NcaSparseStorage>> {
        let header = header_reader.header();
        let sparse_info = &header.sparse_info;
        let table_header = sparse_info.bucket.header;
        table_header.verify()?;
        if table_header.entry_count == 0 {
            let fs_index = header_reader.fs_index();
            let size = self.reader.fs_end_offset(fs_index) - self.reader.fs_offset(fs_index);
            if size < 0 {
                return Err(fs::INVALID_NCA_HEADER);
            }
            return share(SparseStorage::empty(size));
        }

        let error = fs::NCA_BASE_STORAGE_OUT_OF_RANGE_B;
        let physical_offset = sparse_info.physical_offset;
        let physical_size = sparse_info.physical_size().ok_or(error)?;
        let (body, meta);
        if header.has_sparse_meta_hash_layer() {
            let hash_info = &header.meta_data_hash_data_info;
            let hash_end = { hash_info.offset }
                .checked_add(hash_info.size)
                .ok_or(error)?;
            let body_size = align_up(hash_end, CTR_BLOCK_SIZE as i64);
            body = self.create_body_sub_storage(physical_offset, body_size)?;
            if header.meta_data_hash_type != NcaMetaDataHashType::HIERARCHICAL_INTEGRITY {
                return Err(fs::ROM_NCA_INVALID_SPARSE_META_DATA_HASH_TYPE);
            }
            meta = self.create_verified_sparse_meta_storage(
                body.clone(),
                header,
                &mut context.sparse_layer_info_storage,
            )?;
        } else {
            body = self.create_body_sub_storage(physical_offset, physical_size)?;
            meta = self.create_sparse_meta_storage(body.clone(), header)?;
        }
        context.sparse_storage_meta_storage = Some(meta.clone());
        share(SparseStorage::new(
            open_table(&meta, &table_header)?,
            SubStorage::new(body, 0, physical_size),
        ))
    }

    fn create_sparse_meta_storage(
        &self,
        body: SharedStorage,
        header: &NcaFsHeader,
    ) -> Result<SharedStorage> {
        let sparse_info = &header.sparse_info;
        let bucket = sparse_info.bucket;
        let error = fs::NCA_BASE_STORAGE_OUT_OF_RANGE_B;
        check_range(bucket.offset, bucket.size, body.size()?, error)?;
        let encrypted = share_range(body, bucket.offset, bucket.size)?;
        let decrypted = self.create_aes_ctr_storage(
            encrypted,
            sparse_info.physical_offset + bucket.offset,
            sparse_info.aes_ctr_upper_iv(header.aes_ctr_upper_iv),
        )?;
        self.create_buffered_storage(decrypted, SPARSE_TABLE_CACHE)
    }

    #[doc(alias = "CreateSparseStorageMetaStorageWithVerification")]
    fn create_verified_sparse_meta_storage(
        &self,
        body: SharedStorage,
        header: &NcaFsHeader,
        layer_info: &mut Option<SharedStorage>,
    ) -> Result<SharedStorage> {
        let sparse_info = &header.sparse_info;
        let physical_offset = sparse_info.physical_offset;
        let bucket = sparse_info.bucket;
        let hash_info = &header.meta_data_hash_data_info;
        let hash_offset = hash_info.offset;
        let hash_size = align_up(hash_info.size, CTR_BLOCK_SIZE as i64);

        let error = fs::NCA_BASE_STORAGE_OUT_OF_RANGE_B;
        let body_size = body.size()?;
        check_offset_and_size_or(bucket.offset, bucket.size, error)?;
        let table_end = bucket.offset + bucket.size;
        if table_end - physical_offset > body_size {
            return Err(error);
        }
        check_range(hash_offset, hash_size, body_size, error)?;
        if table_end > hash_offset || !is_aligned(hash_offset, CTR_BLOCK_SIZE as i64) {
            return Err(fs::ROM_NCA_INVALID_SPARSE_META_DATA_HASH_DATA_OFFSET);
        }
        if !is_aligned(bucket.offset, CTR_BLOCK_SIZE as i64) {
            return Err(fs::INVALID_NCA_FS_HEADER);
        }

        let encrypted_size = hash_offset + hash_size - bucket.offset;
        let encrypted = share_range(body, bucket.offset, encrypted_size)?;
        let decrypted = self.create_aes_ctr_storage(
            encrypted,
            physical_offset + bucket.offset,
            sparse_info.aes_ctr_upper_iv(header.aes_ctr_upper_iv),
        )?;
        let verified = self
            .create_integrity_storage_for_meta(decrypted, bucket.offset, hash_info, layer_info)
            .map_err(|error| match error {
                fs::INVALID_NCA_META_DATA_HASH_DATA_SIZE => {
                    fs::ROM_NCA_INVALID_SPARSE_META_DATA_HASH_DATA_SIZE
                }
                fs::INVALID_NCA_META_DATA_HASH_DATA_HASH => {
                    fs::ROM_NCA_INVALID_SPARSE_META_DATA_HASH_DATA_HASH
                }
                error => error,
            })?;
        share_range(verified, 0, bucket.size)
    }

    fn create_aes_ctr_ex_meta_storage(
        &self,
        base: SharedStorage,
        offset: i64,
        header: &NcaFsHeader,
    ) -> Result<SharedStorage> {
        let NcaPatchInfo {
            indirect,
            aes_ctr_ex,
        } = header.patch_info;
        if indirect.size <= 0 {
            return Err(fs::INVALID_NCA_PATCH_INFO_INDIRECT_SIZE);
        }
        if aes_ctr_ex.size <= 0 {
            return Err(fs::INVALID_NCA_PATCH_INFO_AES_CTR_EX_SIZE);
        }
        if { indirect.offset }.saturating_add(indirect.size) > aes_ctr_ex.offset {
            return Err(fs::INVALID_NCA_PATCH_INFO_AES_CTR_EX_OFFSET);
        }
        let meta_offset = aes_ctr_ex.offset;
        let meta_size = align_up(aes_ctr_ex.size, XTS_BLOCK_SIZE as i64);
        let error = fs::NCA_BASE_STORAGE_OUT_OF_RANGE_B;
        check_range(meta_offset, meta_size, base.size()?, error)?;

        let mut meta = share_range(base, meta_offset, meta_size)?;
        if header.encryption_type != NcaEncryptionType::NONE {
            let upper_iv = header.aes_ctr_upper_iv;
            meta = self.create_aes_ctr_storage(meta, offset + meta_offset, upper_iv)?;
        }
        let meta = self.create_buffered_storage(meta, AES_CTR_EX_TABLE_CACHE)?;
        Ok(share(AlignmentMatchingStorage::<_, CTR_BLOCK_SIZE>::new(
            meta,
        ))?)
    }

    fn create_aes_ctr_ex_storage(
        &self,
        base: SharedStorage,
        meta: &SharedStorage,
        counter_offset: i64,
        header: &NcaFsHeader,
        layer: &mut Option<Arc<NcaAesCtrExStorage>>,
    ) -> Result<SharedStorage> {
        let aes_ctr_ex = header.patch_info.aes_ctr_ex;
        let table_header = aes_ctr_ex.header;
        table_header.verify()?;
        let data = SubStorage::new(base, 0, aes_ctr_ex.offset);
        let create = |decryptor| {
            let table = match table_header.entry_count {
                0 => None,
                _ => Some(open_table(meta, &table_header)?),
            };
            share(AesCtrCounterExtendedStorage::new(
                table,
                data.clone(),
                header.aes_ctr_upper_iv.secure_value,
                counter_offset,
                decryptor,
            ))
        };
        let external = |key| create(AesCtrDecryptor::external(self.reader.crypto().clone(), key));

        if let Some(key) = self.reader.external_decryption_key() {
            let storage = external(AesCtrKey::External(*key))?;
            *layer = Some(storage.clone());
            return Ok(share(AlignmentMatchingStorage::<_, CTR_BLOCK_SIZE>::new(
                storage,
            ))?);
        }
        let key = self.reader.decryption_key(NcaDecryptionKey::AesCtr);
        let software = create(AesCtrDecryptor::software(key)?)?;
        *layer = Some(software.clone());
        let Some(key) = self.hardware_key() else {
            return Ok(share(AlignmentMatchingStorage::<_, CTR_BLOCK_SIZE>::new(
                software,
            ))?);
        };
        let storage = SwitchStorage::new(external(key)?, software, uses_hardware_aes);
        Ok(share(AlignmentMatchingStorage::<_, CTR_BLOCK_SIZE>::new(
            storage,
        ))?)
    }

    fn create_indirect_meta_storage(
        &self,
        base: SharedStorage,
        patch_info: &NcaPatchInfo,
    ) -> Result<SharedStorage> {
        let bucket = patch_info.indirect;
        let error = fs::NCA_BASE_STORAGE_OUT_OF_RANGE_E;
        check_range(bucket.offset, bucket.size, base.size()?, error)?;
        let meta = share_range(base, bucket.offset, bucket.size)?;
        self.create_buffered_storage(meta, INDIRECT_TABLE_CACHE)
    }

    fn create_indirect_storage(
        &self,
        base: SharedStorage,
        original: SharedStorage,
        meta: &SharedStorage,
        patch_info: &NcaPatchInfo,
    ) -> Result<Arc<NcaIndirectStorage>> {
        let bucket = patch_info.indirect;
        let table_header = bucket.header;
        table_header.verify()?;
        let error = fs::INVALID_NCA_INDIRECT_STORAGE_OUT_OF_RANGE;
        check_table_size::<crate::indirect::IndirectEntry>(&table_header, bucket.size, error)?;

        let patch_size = bucket.offset;
        let patch = share_range(base, 0, patch_size)?;
        let patch = self.create_buffered_storage(patch, INDIRECT_DATA_CACHE)?;
        let table = open_table(meta, &table_header)?;
        let original_size = original.size()?;
        share(IndirectStorage::new(
            table,
            SubStorage::new(original, 0, original_size),
            SubStorage::new(patch, 0, patch_size),
        ))
    }

    /// Opens both tables of an update, with the hashes that protect them. Returns the table of the
    /// counters first.
    fn create_patch_meta_storage(
        &self,
        base: SharedStorage,
        offset: i64,
        header: &NcaFsHeader,
        layer_info: &mut Option<SharedStorage>,
    ) -> Result<(SharedStorage, SharedStorage)> {
        let NcaPatchInfo {
            indirect,
            aes_ctr_ex,
        } = header.patch_info;
        let hash_info = &header.meta_data_hash_data_info;
        let hash_offset = hash_info.offset;
        let hash_size = align_up(hash_info.size, CTR_BLOCK_SIZE as i64);
        if indirect.size <= 0 {
            return Err(fs::INVALID_NCA_PATCH_INFO_INDIRECT_SIZE);
        }
        if aes_ctr_ex.size < 0 {
            return Err(fs::INVALID_NCA_PATCH_INFO_AES_CTR_EX_SIZE);
        }
        if { indirect.offset }.saturating_add(indirect.size) > aes_ctr_ex.offset {
            return Err(fs::INVALID_NCA_PATCH_INFO_AES_CTR_EX_OFFSET);
        }
        if { aes_ctr_ex.offset }.saturating_add(aes_ctr_ex.size) > hash_offset {
            return Err(fs::ROM_NCA_INVALID_PATCH_META_DATA_HASH_DATA_OFFSET);
        }
        let base_size = base.size()?;
        let error = fs::NCA_BASE_STORAGE_OUT_OF_RANGE_E;
        check_range(indirect.offset, indirect.size, base_size, error)?;
        let error = fs::NCA_BASE_STORAGE_OUT_OF_RANGE_B;
        check_range(aes_ctr_ex.offset, aes_ctr_ex.size, base_size, error)?;
        check_range(hash_offset, hash_size, base_size, error)?;

        let encrypted_size = hash_offset + hash_size - indirect.offset;
        let encrypted = share_range(base, indirect.offset, encrypted_size)?;
        let decrypted = self.create_aes_ctr_storage(
            encrypted,
            offset + indirect.offset,
            header.aes_ctr_upper_iv,
        )?;
        let verified = self
            .create_integrity_storage_for_meta(decrypted, indirect.offset, hash_info, layer_info)
            .map_err(|error| match error {
                fs::INVALID_NCA_META_DATA_HASH_DATA_SIZE => {
                    fs::ROM_NCA_INVALID_PATCH_META_DATA_HASH_DATA_SIZE
                }
                fs::INVALID_NCA_META_DATA_HASH_DATA_HASH => {
                    fs::ROM_NCA_INVALID_PATCH_META_DATA_HASH_DATA_HASH
                }
                error => error,
            })?;
        let aes_ctr_ex_offset = aes_ctr_ex.offset - indirect.offset;
        Ok((
            share_range(verified.clone(), aes_ctr_ex_offset, aes_ctr_ex.size)?,
            share_range(verified, 0, indirect.size)?,
        ))
    }

    /// Checks tables with the hashes that `hash_info` names. Its offset counts from the start of the
    /// section, the storage begins at `offset`.
    #[doc(alias = "CreateIntegrityVerificationStorageForMeta")]
    fn create_integrity_storage_for_meta(
        &self,
        base: SharedStorage,
        offset: i64,
        hash_info: &NcaMetaDataHashDataInfo,
        layer_info: &mut Option<SharedStorage>,
    ) -> Result<SharedStorage> {
        if hash_info.size != size_of::<NcaMetaDataHashData>() as i64 {
            return Err(fs::INVALID_NCA_META_DATA_HASH_DATA_SIZE);
        }
        let hash_data_offset = hash_info.offset - offset;
        let mut hash_data = NcaMetaDataHashData::zeroed();
        base.read(hash_data_offset, bytemuck::bytes_of_mut(&mut hash_data))?;
        let hash = HashAlgorithm::Sha2.hash(bytemuck::bytes_of(&hash_data));
        if !ams_crypto::constant_time_eq(&hash, &hash_info.hash) {
            return Err(fs::INVALID_NCA_META_DATA_HASH_DATA_HASH);
        }

        let layer_info_offset = hash_data.layer_info_offset;
        if !(offset..=hash_info.offset).contains(&layer_info_offset) {
            return Err(fs::ROM_NCA_INVALID_INTEGRITY_LAYER_INFO_OFFSET);
        }
        let layer_info_offset = layer_info_offset - offset;
        let layer_info_size = hash_data_offset + hash_info.size - layer_info_offset;
        *layer_info = Some(share_range(
            base.clone(),
            layer_info_offset,
            layer_info_size,
        )?);

        let cache = IntegrityCacheSettings {
            max_data_count: 16,
            max_hash_count: 2,
            buffer_level: 0,
        };
        let meta_info = &hash_data.integrity_meta_info;
        let base = share_range(base, 0, hash_data_offset)?;
        self.create_integrity_storage(base, meta_info, layer_info_offset, cache)
    }

    /// Adds hashes in several layers. If `layer_info_offset` is not zero, the hashes begin there and the
    /// data is at the start.
    #[doc(alias(
        "CreateIntegrityVerificationStorage",
        "CreateIntegrityVerificationStorageImpl"
    ))]
    fn create_integrity_storage(
        &self,
        base: SharedStorage,
        meta_info: &NcaIntegrityMetaInfo,
        layer_info_offset: i64,
        cache: IntegrityCacheSettings,
    ) -> Result<SharedStorage> {
        let information = &meta_info.meta.information;
        let max_layers = information.max_layers as usize;
        if !(INTEGRITY_MIN_LAYER_COUNT..=INTEGRITY_MAX_LAYER_COUNT).contains(&max_layers) {
            return Err(fs::INVALID_NCA_HIERARCHICAL_INTEGRITY_VERIFICATION_LAYER_COUNT);
        }
        let (hash_levels, data_level) =
            information.levels[..max_layers - 1].split_at(max_layers - 2);
        let data_level = &data_level[0];
        let base_size = base.size()?;
        let error = fs::NCA_BASE_STORAGE_OUT_OF_RANGE_D;
        let hash_offset = |offset: i64| offset.checked_add(layer_info_offset).ok_or(error);
        for level in hash_levels {
            check_range(hash_offset(level.offset)?, level.size, base_size, error)?;
        }
        let (data_offset, data_size) = match layer_info_offset {
            0 => (data_level.offset, data_level.size),
            _ => (0, data_level.size),
        };
        check_range(data_offset, data_size, base_size, error)?;
        if layer_info_offset > 0 && data_size > layer_info_offset {
            return Err(fs::ROM_NCA_INVALID_INTEGRITY_LAYER_INFO_OFFSET);
        }

        let data = SubStorage::new(base.clone(), data_offset, data_size);
        let mut storages: [_; INTEGRITY_MAX_LAYER_COUNT - 1] =
            core::array::from_fn(|_| data.clone());
        for (storage, level) in storages.iter_mut().zip(hash_levels) {
            *storage = SubStorage::new(base.clone(), hash_offset(level.offset)?, level.size);
        }
        Ok(share(IntegrityRomFsStorage::new(
            information,
            meta_info.master_hash,
            &storages[..max_layers - 1],
            &self.buffer_manager,
            cache,
            HashAlgorithm::Sha2,
        )?)?)
    }

    fn create_compressed_storage(
        &self,
        base: SharedStorage,
        compression_info: &NcaCompressionInfo,
        meta: &mut Option<SharedStorage>,
    ) -> Result<Arc<NcaCompressedStorage>> {
        let bucket = compression_info.bucket;
        let table_header = bucket.header;
        table_header.verify()?;
        let error = fs::INVALID_COMPRESSED_STORAGE_SIZE;
        check_table_size::<crate::compressed::CompressedEntry>(&table_header, bucket.size, error)?;
        check_offset_and_size_or(bucket.offset, bucket.size, error)?;

        let table_storage = share_range(base.clone(), bucket.offset, bucket.size)?;
        *meta = Some(table_storage.clone());
        share(CompressedStorage::new(
            open_table(&table_storage, &table_header)?,
            SubStorage::new(base, 0, bucket.offset),
            self.buffer_manager.clone(),
            &COMPRESSED_STORAGE_SETTINGS,
        )?)
    }
}

/// Returns `error` if a range has negative numbers or ends behind the largest offset.
fn check_offset_and_size_or(offset: i64, size: i64, error: Error) -> Result {
    check_range(offset, size, i64::MAX, error)
}

/// Uses `hashes` for the range up to the data, which is not encrypted, and `data` behind it.
fn create_region_switch_storage(
    header: &NcaFsHeader,
    hashes: SharedStorage,
    data: SharedStorage,
) -> Result<SharedStorage> {
    let size = header.hash_target_offset()?;
    if size < 0 {
        return Err(fs::INVALID_NCA_FS_HEADER);
    }
    let region = Region { offset: 0, size };
    Ok(share(RegionSwitchStorage::new(hashes, data, region))?)
}

/// Adds one layer of hashes that a master hash protects.
fn create_sha256_storage(
    base: SharedStorage,
    hash_data: &NcaHierarchicalSha256Data,
) -> Result<SharedStorage> {
    /// The number of blocks in the cache.
    const CACHE_BLOCK_COUNT: usize = 2;

    let block_size = usize::try_from(hash_data.block_size)
        .ok()
        .filter(|size| size.is_power_of_two() && *size <= PooledBuffer::MAX_LARGE_SIZE)
        .ok_or(fs::INVALID_HIERARCHICAL_SHA256_BLOCK_SIZE)?;
    let layer_count = HierarchicalSha256Storage::<SharedSubStorage>::LAYER_COUNT;
    if hash_data.layer_count.cast_unsigned() != layer_count - 1 {
        return Err(fs::INVALID_HIERARCHICAL_SHA256_LAYER_COUNT);
    }
    let [hash_region, data_region, ..] = hash_data.regions;

    let error = fs::ALLOCATION_MEMORY_FAILED_IN_NCA_FILE_SYSTEM_DRIVER_I;
    let hashes_size = usize::try_from(hash_region.size).map_err(|_| error)?;
    // Wrong headers ask for gigabytes, so nothing is written before the ranges were checked.
    let mut hashes = Vec::new();
    hashes.try_reserve_exact(hashes_size).map_err(|_| error)?;
    let blocks = try_buffer(CACHE_BLOCK_COUNT * block_size, error)?;

    let base_size = base.size()?;
    let error = fs::NCA_BASE_STORAGE_OUT_OF_RANGE_C;
    check_range(hash_region.offset, hash_region.size, base_size, error)?;
    check_range(data_region.offset, data_region.size, base_size, error)?;
    hashes.resize(hashes_size, 0);
    let storage = HierarchicalSha256Storage::new(
        &hash_data.master_hash,
        SubStorage::new(base.clone(), hash_region.offset, hash_region.size),
        SubStorage::new(base, data_region.offset, data_region.size),
        block_size,
        hashes,
        HashAlgorithm::Sha2,
    )?;
    let storage = ReadOnlyBlockCacheStorage::new(storage, block_size, blocks)?;
    Ok(share(AlignmentMatchingStoragePooledBuffer::new(
        storage, block_size,
    ))?)
}
