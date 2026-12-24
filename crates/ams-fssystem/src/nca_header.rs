// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The headers of a content archive (NCA).
//!
//! An archive begins with an [`NcaHeader`], and one [`NcaFsHeader`] for each of its up to four
//! sections follows. All of that is encrypted.

use core::fmt;
use core::mem::offset_of;

use ams_fs::RightsId;
use ams_results::{Result, fs};
use bytemuck::{Pod, Zeroable};

use crate::bucket_tree::BucketTreeHeader;
use crate::hash::Hash;
use crate::hierarchical_integrity::{IntegrityLevelInformation, IntegrityMetaInformation};

ams_ncm_types::open_enums! {
    /// What an archive contains.
    #[doc(alias = "NcaHeader::ContentType")]
    pub struct NcaContentType(u8) {
        PROGRAM = 0,
        META = 1,
        CONTROL = 2,
        MANUAL = 3,
        DATA = 4,
        PUBLIC_DATA = 5,
    }

    /// Where an archive comes from.
    #[doc(alias = "NcaHeader::DistributionType")]
    pub struct NcaDistributionType(u8) {
        DOWNLOAD = 0,
        GAME_CARD = 1,
    }

    /// How the headers are encrypted.
    #[doc(alias = "NcaHeader::EncryptionType")]
    pub struct NcaHeaderEncryptionType(u8) {
        AUTO = 0,
        NONE = 1,
    }

    /// The file system in a section.
    #[doc(alias = "NcaFsHeader::FsType")]
    pub struct NcaFsType(u8) {
        ROM_FS = 0,
        PARTITION_FS = 1,
    }

    /// How a section is encrypted.
    #[doc(alias = "NcaFsHeader::EncryptionType")]
    pub struct NcaEncryptionType(u8) {
        AUTO = 0,
        NONE = 1,
        AES_XTS = 2,
        AES_CTR = 3,
        AES_CTR_EX = 4,
        AES_CTR_SKIP_LAYER_HASH = 5,
        AES_CTR_EX_SKIP_LAYER_HASH = 6,
    }

    /// Which hashes protect a section.
    #[doc(alias = "NcaFsHeader::HashType")]
    pub struct NcaHashType(u8) {
        AUTO = 0,
        NONE = 1,
        HIERARCHICAL_SHA256 = 2,
        HIERARCHICAL_INTEGRITY = 3,
        AUTO_SHA3 = 4,
        HIERARCHICAL_SHA3_256 = 5,
        HIERARCHICAL_INTEGRITY_SHA3 = 6,
    }

    /// Which hashes protect the tables of a section.
    #[doc(alias = "NcaFsHeader::MetaDataHashType")]
    pub struct NcaMetaDataHashType(u8) {
        NONE = 0,
        HIERARCHICAL_INTEGRITY = 1,
    }
}

/// The keys in the key area of an archive.
#[doc(alias = "NcaHeader::DecryptionKey")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum NcaDecryptionKey {
    AesXts1 = 0,
    AesXts2 = 1,
    AesCtr = 2,
    AesCtrEx = 3,
    /// Like [`AesCtr`](Self::AesCtr), for AES in hardware.
    AesCtrHw = 4,
}

impl NcaDecryptionKey {
    #[doc(alias = "DecryptionKey_Count")]
    pub const COUNT: usize = 5;
}

/// Where a section is.
#[doc(alias = "NcaHeader::FsInfo")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct NcaFsInfo {
    pub start_sector: u32,
    pub end_sector: u32,
    pub hash_sectors: u32,
    pub reserved: u32,
}

/// The first header of an archive.
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct NcaHeader {
    /// The signature of everything from `magic` on.
    pub header_sign_1: [u8; NcaHeader::SIGNATURE_SIZE],
    /// Another signature of the same data. The key for it is in the program.
    pub header_sign_2: [u8; NcaHeader::SIGNATURE_SIZE],
    pub magic: u32,
    pub distribution_type: NcaDistributionType,
    pub content_type: NcaContentType,
    pub key_generation: u8,
    pub key_index: u8,
    pub content_size: u64,
    pub program_id: u64,
    pub content_index: u32,
    pub sdk_addon_version: u32,
    pub key_generation_2: u8,
    #[doc(alias = "header1_signature_key_generation")]
    pub header_sign_1_key_generation: u8,
    pub reserved_222: [u8; 2],
    pub reserved_224: [u32; 3],
    pub rights_id: RightsId,
    pub fs_info: [NcaFsInfo; NcaHeader::FS_COUNT_MAX],
    pub fs_header_hash: [Hash; NcaHeader::FS_COUNT_MAX],
    /// The keys that [`NcaDecryptionKey`] names, encrypted.
    pub encrypted_key_area: [u8; NcaHeader::ENCRYPTED_KEY_AREA_SIZE],
}

const _: () = {
    assert!(size_of::<NcaHeader>() == NcaHeader::SIZE);
    assert!(offset_of!(NcaHeader, magic) == 0x200);
    assert!(offset_of!(NcaHeader, key_generation_2) == 0x220);
    assert!(offset_of!(NcaHeader, rights_id) == 0x230);
    assert!(offset_of!(NcaHeader, fs_info) == 0x240);
    assert!(offset_of!(NcaHeader, encrypted_key_area) == 0x300);
};

impl NcaHeader {
    #[doc(alias = "Magic0")]
    pub const MAGIC_0: u32 = u32::from_le_bytes(*b"NCA0");
    #[doc(alias = "Magic1")]
    pub const MAGIC_1: u32 = u32::from_le_bytes(*b"NCA1");
    #[doc(alias = "Magic2")]
    pub const MAGIC_2: u32 = u32::from_le_bytes(*b"NCA2");
    #[doc(alias = "Magic3")]
    pub const MAGIC_3: u32 = u32::from_le_bytes(*b"NCA3");
    /// The version that is in use.
    pub const MAGIC: u32 = Self::MAGIC_3;

    pub const SIZE: usize = 0x400;
    #[doc(alias = "FsCountMax")]
    pub const FS_COUNT_MAX: usize = 4;
    #[doc(alias = "HeaderSignSize")]
    pub const SIGNATURE_SIZE: usize = 0x100;
    #[doc(alias = "EncryptedKeyAreaSize")]
    pub const ENCRYPTED_KEY_AREA_SIZE: usize = 0x100;
    #[doc(alias = "SectorSize")]
    pub const SECTOR_SIZE: usize = 0x200;
    #[doc(alias = "XtsBlockSize")]
    pub const XTS_BLOCK_SIZE: usize = 0x200;
    #[doc(alias = "CtrBlockSize")]
    pub const CTR_BLOCK_SIZE: usize = 0x10;

    #[doc(alias = "SectorToByte")]
    pub const fn sector_to_byte(sector: u32) -> u64 {
        sector as u64 * Self::SECTOR_SIZE as u64
    }

    #[doc(alias = "ByteToSector")]
    pub const fn byte_to_sector(byte: u64) -> u32 {
        (byte / Self::SECTOR_SIZE as u64) as u32
    }

    /// Returns the generation of the key that has encrypted the key area.
    #[doc(alias = "GetProperKeyGeneration")]
    pub fn proper_key_generation(&self) -> u8 {
        self.key_generation.max(self.key_generation_2)
    }

    /// Returns what both signatures sign.
    pub fn signed_data(&self) -> &[u8] {
        &bytemuck::bytes_of(self)[offset_of!(Self, magic)..]
    }

    /// Returns a key from the key area.
    pub fn encrypted_key(&self, key: NcaDecryptionKey) -> [u8; 16] {
        self.encrypted_key_area.as_chunks().0[key as usize]
    }
}

impl fmt::Debug for NcaHeader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NcaHeader")
            .field("content_type", &self.content_type)
            .field("program_id", &format_args!("{:016x}", self.program_id))
            .field("rights_id", &self.rights_id)
            .field("fs_info", &self.fs_info)
            .finish_non_exhaustive()
    }
}

/// Where a table is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C, packed(4))]
pub struct NcaBucketInfo {
    pub offset: i64,
    pub size: i64,
    pub header: BucketTreeHeader,
}

/// The tables of an update.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct NcaPatchInfo {
    /// The table that tells which data is new.
    #[doc(alias("indirect_offset", "indirect_size", "indirect_header"))]
    pub indirect: NcaBucketInfo,
    /// The table with the counters of the encryption.
    #[doc(alias("aes_ctr_ex_offset", "aes_ctr_ex_size", "aes_ctr_ex_header"))]
    pub aes_ctr_ex: NcaBucketInfo,
}

impl NcaPatchInfo {
    #[doc(alias = "HasIndirectTable")]
    pub const fn has_indirect_table(&self) -> bool {
        self.indirect.size != 0
    }

    #[doc(alias = "HasAesCtrExTable")]
    pub const fn has_aes_ctr_ex_table(&self) -> bool {
        self.aes_ctr_ex.size != 0
    }
}

/// The upper half of the counters of a section.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct NcaAesCtrUpperIv {
    pub generation: u32,
    pub secure_value: u32,
}

impl NcaAesCtrUpperIv {
    pub const fn value(self) -> u64 {
        (self.secure_value as u64) << 32 | self.generation as u64
    }
}

/// The table of a section with holes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C, packed(4))]
pub struct NcaSparseInfo {
    pub bucket: NcaBucketInfo,
    /// Where the data and the table begin in the archive.
    pub physical_offset: i64,
    pub generation: u16,
    pub reserved: [u8; 6],
}

impl NcaSparseInfo {
    /// Returns the size of the data and the table, or [`None`] if there cannot be one.
    #[doc(alias = "GetPhysicalSize")]
    pub const fn physical_size(&self) -> Option<i64> {
        let (offset, size) = (self.bucket.offset, self.bucket.size);
        offset.checked_add(size)
    }

    /// Returns the counters of the table.
    #[doc(alias("MakeAesCtrUpperIv", "GetGeneration"))]
    pub const fn aes_ctr_upper_iv(&self, upper_iv: NcaAesCtrUpperIv) -> NcaAesCtrUpperIv {
        NcaAesCtrUpperIv {
            generation: (self.generation as u32) << 16,
            secure_value: upper_iv.secure_value,
        }
    }
}

/// The table of a compressed section.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct NcaCompressionInfo {
    pub bucket: NcaBucketInfo,
    pub reserved: [u8; 8],
}

/// Where the [`NcaMetaDataHashData`] is, and its hash.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C, packed(4))]
pub struct NcaMetaDataHashDataInfo {
    pub offset: i64,
    pub size: i64,
    pub hash: Hash,
}

/// A layer of a section with [`HIERARCHICAL_SHA256`](NcaHashType::HIERARCHICAL_SHA256).
#[doc(alias = "NcaFsHeader::Region")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C, packed(4))]
pub struct NcaRegion {
    pub offset: i64,
    pub size: i64,
}

/// The hashes of a section with [`HIERARCHICAL_SHA256`](NcaHashType::HIERARCHICAL_SHA256).
#[doc(alias = "NcaFsHeader::HashData::HierarchicalSha256Data")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct NcaHierarchicalSha256Data {
    #[doc(alias = "fs_data_master_hash")]
    pub master_hash: Hash,
    #[doc(alias = "hash_block_size")]
    pub block_size: i32,
    /// The number of layers without the master hash.
    #[doc(alias = "hash_layer_count")]
    pub layer_count: i32,
    #[doc(alias = "hash_layer_region")]
    pub regions: [NcaRegion; NcaHierarchicalSha256Data::LAYER_COUNT_MAX],
}

impl NcaHierarchicalSha256Data {
    #[doc(alias = "HashLayerCountMax")]
    pub const LAYER_COUNT_MAX: usize = 5;
}

/// The hashes of a section with [`HIERARCHICAL_INTEGRITY`](NcaHashType::HIERARCHICAL_INTEGRITY).
#[doc(alias = "NcaFsHeader::HashData::IntegrityMetaInfo")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct NcaIntegrityMetaInfo {
    #[doc(alias = "level_hash_info")]
    pub meta: IntegrityMetaInformation,
    pub master_hash: Hash,
}

impl NcaIntegrityMetaInfo {
    /// Returns the last level, which has the data, if the number of levels is possible.
    fn data_level(&self) -> Option<&IntegrityLevelInformation> {
        let information = &self.meta.information;
        let index = information.max_layers.checked_sub(2)?;
        information.levels.get(index as usize)
    }
}

/// The hashes of a section. [`NcaFsHeader::hash_type`] tells what they look like.
#[doc(alias = "NcaFsHeader::HashData")]
#[derive(Clone, Copy, PartialEq, Eq, Pod, Zeroable)]
#[repr(C, align(4))]
pub struct NcaHashData(pub [u8; NcaHashData::SIZE]);

impl NcaHashData {
    pub const SIZE: usize = 0xF8;

    #[doc(alias = "hierarchical_sha256_data")]
    pub fn hierarchical_sha256(&self) -> NcaHierarchicalSha256Data {
        bytemuck::pod_read_unaligned(&self.0[..size_of::<NcaHierarchicalSha256Data>()])
    }

    #[doc(alias = "integrity_meta_info")]
    pub fn integrity(&self) -> NcaIntegrityMetaInfo {
        bytemuck::pod_read_unaligned(&self.0[..size_of::<NcaIntegrityMetaInfo>()])
    }
}

impl From<NcaHierarchicalSha256Data> for NcaHashData {
    fn from(data: NcaHierarchicalSha256Data) -> Self {
        let mut hash_data = Self::zeroed();
        hash_data.0[..size_of_val(&data)].copy_from_slice(bytemuck::bytes_of(&data));
        hash_data
    }
}

impl From<NcaIntegrityMetaInfo> for NcaHashData {
    fn from(data: NcaIntegrityMetaInfo) -> Self {
        let mut hash_data = Self::zeroed();
        hash_data.0[..size_of_val(&data)].copy_from_slice(bytemuck::bytes_of(&data));
        hash_data
    }
}

impl fmt::Debug for NcaHashData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NcaHashData").finish_non_exhaustive()
    }
}

/// The header of a section.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct NcaFsHeader {
    pub version: u16,
    pub fs_type: NcaFsType,
    pub hash_type: NcaHashType,
    pub encryption_type: NcaEncryptionType,
    pub meta_data_hash_type: NcaMetaDataHashType,
    pub reserved: [u8; 2],
    pub hash_data: NcaHashData,
    pub patch_info: NcaPatchInfo,
    pub aes_ctr_upper_iv: NcaAesCtrUpperIv,
    pub sparse_info: NcaSparseInfo,
    pub compression_info: NcaCompressionInfo,
    /// The hashes of the tables in `patch_info` for an update, or of the table in `sparse_info` for a
    /// section with holes.
    pub meta_data_hash_data_info: NcaMetaDataHashDataInfo,
    pub pad: [u8; 0x30],
}

const _: () = {
    assert!(size_of::<NcaFsHeader>() == NcaFsHeader::SIZE);
    assert!(offset_of!(NcaFsHeader, hash_data) == 0x8);
    assert!(offset_of!(NcaFsHeader, patch_info) == 0x100);
    assert!(offset_of!(NcaFsHeader, aes_ctr_upper_iv) == 0x140);
    assert!(offset_of!(NcaFsHeader, sparse_info) == 0x148);
    assert!(offset_of!(NcaFsHeader, compression_info) == 0x178);
    assert!(offset_of!(NcaFsHeader, meta_data_hash_data_info) == 0x1A0);
    assert!(size_of::<NcaHierarchicalSha256Data>() == 0x78);
    assert!(size_of::<NcaIntegrityMetaInfo>() == 0xE0);
};

impl NcaFsHeader {
    pub const SIZE: usize = 0x200;

    /// Returns whether the hashes are not encrypted.
    #[doc(alias = "IsSkipLayerHashEncryption")]
    pub fn skips_layer_hash_encryption(&self) -> bool {
        matches!(
            self.encryption_type,
            NcaEncryptionType::AES_CTR_SKIP_LAYER_HASH
                | NcaEncryptionType::AES_CTR_EX_SKIP_LAYER_HASH
        )
    }

    /// Returns where the hashes end and the data starts.
    ///
    /// # Errors
    ///
    /// [`INVALID_NCA_FS_HEADER`](fs::INVALID_NCA_FS_HEADER) if there are no hashes, or if the number
    /// of layers is impossible.
    #[doc(alias = "GetHashTargetOffset")]
    pub fn hash_target_offset(&self) -> Result<i64> {
        match self.hash_type {
            NcaHashType::HIERARCHICAL_INTEGRITY | NcaHashType::HIERARCHICAL_INTEGRITY_SHA3 => {
                let integrity = self.hash_data.integrity();
                integrity.data_level().map(|level| level.offset)
            }
            NcaHashType::HIERARCHICAL_SHA256 | NcaHashType::HIERARCHICAL_SHA3_256 => {
                let data = self.hash_data.hierarchical_sha256();
                let index = (data.layer_count as usize).wrapping_sub(1);
                data.regions.get(index).map(|region| region.offset)
            }
            _ => None,
        }
        .ok_or(fs::INVALID_NCA_FS_HEADER)
    }

    #[doc(alias = "ExistsSparseLayer")]
    pub fn has_sparse_layer(&self) -> bool {
        self.sparse_info.generation != 0
    }

    #[doc(alias = "ExistsCompressionLayer")]
    pub fn has_compression_layer(&self) -> bool {
        let bucket = self.compression_info.bucket;
        bucket.offset != 0 && bucket.size != 0
    }

    #[doc(alias = "ExistsPatchMetaHashLayer")]
    pub fn has_patch_meta_hash_layer(&self) -> bool {
        self.meta_data_hash_data_info.size != 0 && self.patch_info.has_indirect_table()
    }

    #[doc(alias = "ExistsSparseMetaHashLayer")]
    pub fn has_sparse_meta_hash_layer(&self) -> bool {
        self.meta_data_hash_data_info.size != 0 && self.has_sparse_layer()
    }
}

/// The hashes of the tables of a section.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct NcaMetaDataHashData {
    /// Where the hashes begin. The offsets of their layers count from here.
    pub layer_info_offset: i64,
    pub integrity_meta_info: NcaIntegrityMetaInfo,
}

const _: () = assert!(size_of::<NcaMetaDataHashData>() == 0xE8);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_generations() {
        let mut header = NcaHeader::zeroed();
        header.key_generation = 2;
        assert_eq!(header.proper_key_generation(), 2);
        header.key_generation_2 = 7;
        assert_eq!(header.proper_key_generation(), 7);
        assert_eq!(header.signed_data().len(), 0x200);
    }

    #[test]
    fn upper_counters() {
        let upper_iv: NcaAesCtrUpperIv = bytemuck::cast(0x1122_3344_5566_7788u64);
        assert_eq!(upper_iv.value(), 0x1122_3344_5566_7788);
        let mut sparse_info = NcaSparseInfo::zeroed();
        sparse_info.generation = 0xABCD;
        let upper_iv = sparse_info.aes_ctr_upper_iv(upper_iv);
        assert_eq!(upper_iv.value(), 0x1122_3344_ABCD_0000);
    }

    #[test]
    fn hash_target_offsets() {
        let mut header = NcaFsHeader::zeroed();
        assert_eq!(header.hash_target_offset(), Err(fs::INVALID_NCA_FS_HEADER));

        header.hash_type = NcaHashType::HIERARCHICAL_SHA256;
        let mut data = NcaHierarchicalSha256Data::zeroed();
        data.regions[1].offset = 0x4000;
        for (layer_count, offset) in [(0, None), (2, Some(0x4000)), (6, None), (-1, None)] {
            data.layer_count = layer_count;
            header.hash_data = data.into();
            assert_eq!(header.hash_target_offset().ok(), offset);
        }

        header.hash_type = NcaHashType::HIERARCHICAL_INTEGRITY;
        let mut data = NcaIntegrityMetaInfo::zeroed();
        data.meta.information.levels[5].offset = 0x8000;
        for (max_layers, offset) in [(0, None), (1, None), (7, Some(0x8000)), (8, None)] {
            data.meta.information.max_layers = max_layers;
            header.hash_data = data.into();
            assert_eq!(header.hash_target_offset().ok(), offset);
        }
    }
}
