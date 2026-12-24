// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Reads and checks the headers of archives.

use alloc::sync::Arc;
use core::fmt;

use ams_crypto::constant_time_eq;
use ams_fs::{RightsId, Storage, try_arc};
use ams_results::{Result, fs};
use bytemuck::Zeroable;

use crate::SharedStorage;
use crate::aes_xts::{AesXtsStorage, SoftwareXts};
use crate::cipher::AesKey;
use crate::crypto_configuration::{
    HEADER_SIGN_1_KEY_GENERATION_MAX, KEY_AREA_ENCRYPTION_KEY_INDEX_COUNT,
    KEY_AREA_ENCRYPTION_KEY_INDEX_ZERO_KEY, KeyType, NcaCrypto, NcaCryptoConfiguration,
    NcaHeaderDecryption,
};
use crate::hash::{Hash, HashAlgorithm};
use crate::nca_header::{NcaDecryptionKey, NcaFsHeader, NcaHeader, NcaHeaderEncryptionType};

/// The oldest version whose archives are supported.
#[doc(alias = "SdkAddonVersionMin")]
const SDK_ADDON_VERSION_MIN: u32 = 0x000B_0000;

const ZERO_KEY: AesKey = [0; 16];

/// Does not tell how much of the key is zero.
fn is_zero(key: &AesKey) -> bool {
    constant_time_eq(key, &ZERO_KEY)
}

#[doc(alias = "CheckNcaMagic")]
fn check_magic(magic: u32) -> Result {
    match magic {
        NcaHeader::MAGIC => Ok(()),
        NcaHeader::MAGIC_0 | NcaHeader::MAGIC_1 | NcaHeader::MAGIC_2 => {
            Err(fs::UNSUPPORTED_SDK_VERSION)
        }
        _ => Err(fs::INVALID_NCA_SIGNATURE),
    }
}

fn read_header(storage: &SharedStorage) -> Result<NcaHeader> {
    let mut header = NcaHeader::zeroed();
    storage.read(0, bytemuck::bytes_of_mut(&mut header))?;
    Ok(header)
}

/// An archive whose header is right.
pub struct NcaReader {
    header: NcaHeader,
    decryption_keys: [AesKey; NcaDecryptionKey::COUNT],
    external_decryption_key: AesKey,
    body: SharedStorage,
    /// Has the headers of the archive decrypted.
    headers: SharedStorage,
    header_encryption_type: NcaHeaderEncryptionType,
    crypto: Arc<dyn NcaCrypto>,
    prefers_software_aes: bool,
}

impl NcaReader {
    /// Reads the header of the archive in `storage`, and checks its signature.
    #[doc(alias = "Initialize")]
    pub fn new(storage: SharedStorage, configuration: &NcaCryptoConfiguration) -> Result<Self> {
        let crypto = &configuration.crypto;
        let iv = [0; 16];
        let error = fs::ALLOCATION_MEMORY_FAILED_IN_NCA_READER_A;
        let mut headers: SharedStorage = match &configuration.header_decryption {
            NcaHeaderDecryption::EncryptedKeys([data_key, tweak_key]) => {
                let cipher = SoftwareXts::new(
                    &crypto.generate_key(data_key, KeyType::NCA_HEADER_KEY_1),
                    &crypto.generate_key(tweak_key, KeyType::NCA_HEADER_KEY_2),
                );
                let block_size = NcaHeader::XTS_BLOCK_SIZE;
                try_arc(
                    AesXtsStorage::new(storage.clone(), cipher, iv, block_size),
                    error,
                )?
            }
            NcaHeaderDecryption::External(cipher) => {
                let block_size = NcaHeader::XTS_BLOCK_SIZE;
                try_arc(
                    AesXtsStorage::new(storage.clone(), cipher.clone(), iv, block_size),
                    error,
                )?
            }
        };

        let mut header = read_header(&headers)?;
        let mut header_encryption_type = NcaHeaderEncryptionType::AUTO;
        if let Err(error) = check_magic(header.magic) {
            if !configuration.is_plaintext_header_available {
                return Err(error);
            }
            header = read_header(&storage)?;
            check_magic(header.magic).map_err(|_| error)?;
            headers = storage.clone();
            header_encryption_type = NcaHeaderEncryptionType::NONE;
        }

        let sign_1_generation = header.header_sign_1_key_generation;
        if sign_1_generation > HEADER_SIGN_1_KEY_GENERATION_MAX {
            return Err(fs::INVALID_NCA_HEADER1_SIGNATURE_KEY_GENERATION);
        }
        if !crypto.verify_sign_1(
            &header.header_sign_1,
            header.signed_data(),
            sign_1_generation,
        ) {
            return Err(fs::NCA_HEADER_SIGNATURE1_VERIFICATION_FAILED);
        }
        if header.sdk_addon_version < SDK_ADDON_VERSION_MIN {
            return Err(fs::UNSUPPORTED_SDK_VERSION);
        }
        if header.key_index >= KEY_AREA_ENCRYPTION_KEY_INDEX_COUNT
            && header.key_index != KEY_AREA_ENCRYPTION_KEY_INDEX_ZERO_KEY
        {
            return Err(fs::INVALID_NCA_KEY_INDEX);
        }

        // The console never decrypts the keys for XTS and the extended counters.
        let mut decryption_keys = [ZERO_KEY; NcaDecryptionKey::COUNT];
        if header.rights_id == RightsId::INVALID {
            if let NcaHeaderDecryption::EncryptedKeys(_) = configuration.header_decryption {
                let key_type = KeyType::key_area(header.key_index, header.proper_key_generation());
                let encrypted_key = header.encrypted_key(NcaDecryptionKey::AesCtr);
                decryption_keys[NcaDecryptionKey::AesCtr as usize] =
                    crypto.generate_key(&encrypted_key, key_type);
            }
            decryption_keys[NcaDecryptionKey::AesCtrHw as usize] =
                header.encrypted_key(NcaDecryptionKey::AesCtrHw);
        }

        Ok(Self {
            header,
            decryption_keys,
            external_decryption_key: ZERO_KEY,
            body: storage,
            headers,
            header_encryption_type,
            crypto: crypto.clone(),
            prefers_software_aes: false,
        })
    }

    /// Returns the header, whose signature was right.
    #[doc(alias("GetRawData", "GetMagic", "GetDistributionType", "GetContentType"))]
    #[doc(alias("GetHeaderSign1KeyGeneration", "GetKeyIndex", "GetContentSize"))]
    #[doc(alias("GetProgramId", "GetContentIndex", "GetSdkAddonVersion", "GetRightsId"))]
    #[doc(alias("GetFsHeaderHash", "GetFsInfo", "GetEncryptedKey", "GetHeaderSign2"))]
    pub const fn header(&self) -> &NcaHeader {
        &self.header
    }

    #[doc(alias = "GetKeyGeneration")]
    pub fn key_generation(&self) -> u8 {
        self.header.proper_key_generation()
    }

    /// Returns the whole archive, as it is encrypted.
    #[doc(alias = "GetSharedBodyStorage")]
    pub const fn body_storage(&self) -> &SharedStorage {
        &self.body
    }

    /// Returns whether the archive has a section with this index.
    #[doc(alias = "HasFsInfo")]
    pub fn has_fs_info(&self, index: usize) -> bool {
        let info = self.header.fs_info.get(index);
        info.is_some_and(|info| info.start_sector != 0 || info.end_sector != 0)
    }

    /// Returns the number of sections before the first one that is missing.
    #[doc(alias = "GetFsCount")]
    pub fn fs_count(&self) -> usize {
        (0..NcaHeader::FS_COUNT_MAX)
            .take_while(|&index| self.has_fs_info(index))
            .count()
    }

    /// Returns where a section begins.
    ///
    /// # Panics
    ///
    /// Panics if there can be no section with this index.
    #[doc(alias = "GetFsOffset")]
    pub const fn fs_offset(&self, index: usize) -> i64 {
        NcaHeader::sector_to_byte(self.header.fs_info[index].start_sector) as i64
    }

    /// Returns where a section ends.
    ///
    /// # Panics
    ///
    /// Panics if there can be no section with this index.
    #[doc(alias = "GetFsEndOffset")]
    pub const fn fs_end_offset(&self, index: usize) -> i64 {
        NcaHeader::sector_to_byte(self.header.fs_info[index].end_sector) as i64
    }

    /// Returns the size of a section. It is wrong if the section ends before it begins.
    ///
    /// # Panics
    ///
    /// Panics if there can be no section with this index.
    #[doc(alias = "GetFsSize")]
    pub const fn fs_size(&self, index: usize) -> i64 {
        let info = &self.header.fs_info[index];
        NcaHeader::sector_to_byte(info.end_sector.wrapping_sub(info.start_sector)) as i64
    }

    /// Returns a decrypted key from the key area. Keys that cannot be used are zero.
    #[doc(alias = "GetDecryptionKey")]
    pub const fn decryption_key(&self, key: NcaDecryptionKey) -> &AesKey {
        &self.decryption_keys[key as usize]
    }

    /// Returns whether the key area has a key.
    #[doc(alias = "HasValidInternalKey")]
    pub fn has_valid_internal_key(&self) -> bool {
        let (keys, _) = self.header.encrypted_key_area.as_chunks();
        keys[..NcaDecryptionKey::COUNT]
            .iter()
            .any(|key| !is_zero(key))
    }

    /// Returns whether hardware can decrypt the sections with a key from the key area.
    #[doc(alias = "HasInternalDecryptionKeyForAesHw")]
    pub fn has_internal_decryption_key_for_aes_hw(&self) -> bool {
        !is_zero(self.decryption_key(NcaDecryptionKey::AesCtrHw))
    }

    #[doc(alias = "IsSoftwareAesPrioritized")]
    pub const fn is_software_aes_prioritized(&self) -> bool {
        self.prefers_software_aes
    }

    /// Decrypts sections in software, even if hardware can do it.
    #[doc(alias = "PrioritizeSoftwareAes")]
    pub fn prioritize_software_aes(&mut self) {
        self.prefers_software_aes = true;
    }

    /// Returns the access key from the ticket of the archive if there is one.
    #[doc(alias("GetExternalDecryptionKey", "HasExternalDecryptionKey"))]
    pub fn external_decryption_key(&self) -> Option<&AesKey> {
        (!is_zero(&self.external_decryption_key)).then_some(&self.external_decryption_key)
    }

    /// Sets the access key from the ticket of the archive.
    #[doc(alias = "SetExternalDecryptionKey")]
    pub fn set_external_decryption_key(&mut self, key: &AesKey) {
        self.external_decryption_key = *key;
    }

    #[doc(alias("GetExternalDecryptAesCtrFunction"))]
    #[doc(alias("GetExternalDecryptAesCtrFunctionForExternalKey"))]
    pub(crate) const fn crypto(&self) -> &Arc<dyn NcaCrypto> {
        &self.crypto
    }

    /// Returns how the headers are encrypted.
    #[doc(alias = "GetEncryptionType")]
    pub const fn header_encryption_type(&self) -> NcaHeaderEncryptionType {
        self.header_encryption_type
    }

    /// Returns the hash that the second signature signs.
    #[doc(alias = "GetHeaderSign2TargetHash")]
    pub fn header_sign_2_target_hash(&self) -> Hash {
        HashAlgorithm::Sha2.hash(self.header.signed_data())
    }
}

impl fmt::Debug for NcaReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NcaReader")
            .field("header", &self.header)
            .field("header_encryption_type", &self.header_encryption_type)
            .finish_non_exhaustive()
    }
}

/// The header of a section, whose hash was right.
#[derive(Clone, Debug)]
pub struct NcaFsHeaderReader {
    header: NcaFsHeader,
    fs_index: usize,
}

impl NcaFsHeaderReader {
    /// Reads the header of a section and checks its hash.
    ///
    /// # Panics
    ///
    /// Panics if there can be no section with this index.
    #[doc(alias("Initialize", "SetupFsHeaderReader", "NcaReader::ReadHeader"))]
    pub fn new(reader: &NcaReader, fs_index: usize) -> Result<Self> {
        let expected = &reader.header.fs_header_hash[fs_index];
        let mut header = NcaFsHeader::zeroed();
        let offset = NcaHeader::SIZE + NcaFsHeader::SIZE * fs_index;
        reader
            .headers
            .read(offset as i64, bytemuck::bytes_of_mut(&mut header))?;
        let hash = HashAlgorithm::Sha2.hash(bytemuck::bytes_of(&header));
        if !constant_time_eq(expected, &hash) {
            return Err(fs::NCA_FS_HEADER_HASH_VERIFICATION_FAILED);
        }
        Ok(Self { header, fs_index })
    }

    #[doc(alias("GetRawData", "GetVersion", "GetFsType", "GetHashType", "GetHashData"))]
    #[doc(alias(
        "GetEncryptionType",
        "GetPatchInfo",
        "GetAesCtrUpperIv",
        "GetSparseInfo"
    ))]
    #[doc(alias(
        "GetCompressionInfo",
        "GetPatchMetaDataHashDataInfo",
        "GetPatchMetaHashType"
    ))]
    #[doc(alias("GetSparseMetaDataHashDataInfo", "GetSparseMetaHashType"))]
    pub const fn header(&self) -> &NcaFsHeader {
        &self.header
    }

    #[doc(alias = "GetFsIndex")]
    pub const fn fs_index(&self) -> usize {
        self.fs_index
    }
}
