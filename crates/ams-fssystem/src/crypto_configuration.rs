// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The keys of archives, and who can use them.

use alloc::sync::Arc;
use core::fmt;

use ams_crypto::Block;

use crate::aes_ctr::AesCtrKey;
use crate::aes_xts::XtsCipher;
use crate::cipher::AesKey;
use crate::nca_header::NcaHeader;

/// The number of key generations that can be there.
#[doc(alias = "KeyGenerationMax")]
pub const KEY_GENERATION_MAX: u8 = 32;
/// The number of keys that can encrypt a key area, for applications, ocean and the system.
#[doc(alias = "KeyAreaEncryptionKeyIndexCount")]
pub const KEY_AREA_ENCRYPTION_KEY_INDEX_COUNT: u8 = 3;
/// The index that stands for a key of zeros.
#[doc(alias = "KeyAreaEncryptionKeyIndexZeroKey")]
pub const KEY_AREA_ENCRYPTION_KEY_INDEX_ZERO_KEY: u8 = 0xFF;
/// The largest generation of the key for the first signature.
#[doc(alias = "Header1SignatureKeyGenerationMax")]
pub const HEADER_SIGN_1_KEY_GENERATION_MAX: u8 = 1;

pub(crate) const KEY_AREA_ENCRYPTION_KEY_COUNT: i32 =
    KEY_AREA_ENCRYPTION_KEY_INDEX_COUNT as i32 * KEY_GENERATION_MAX as i32;

/// Names a key that has encrypted another one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct KeyType(pub i32);

impl KeyType {
    #[doc(alias = "ZeroKey")]
    pub const ZERO_KEY: Self = Self(-2);
    #[doc(alias = "InvalidKey")]
    pub const INVALID_KEY: Self = Self(-1);
    #[doc(alias = "NcaHeaderKey1")]
    pub const NCA_HEADER_KEY_1: Self = Self(KEY_AREA_ENCRYPTION_KEY_COUNT);
    #[doc(alias = "NcaHeaderKey2")]
    pub const NCA_HEADER_KEY_2: Self = Self(KEY_AREA_ENCRYPTION_KEY_COUNT + 1);
    #[doc(alias = "NcaExternalKey")]
    pub const NCA_EXTERNAL_KEY: Self = Self(KEY_AREA_ENCRYPTION_KEY_COUNT + 2);
    #[doc(alias = "SaveDataDeviceUniqueMac")]
    pub const SAVE_DATA_DEVICE_UNIQUE_MAC: Self = Self(KEY_AREA_ENCRYPTION_KEY_COUNT + 3);
    #[doc(alias = "SaveDataSeedUniqueMac")]
    pub const SAVE_DATA_SEED_UNIQUE_MAC: Self = Self(KEY_AREA_ENCRYPTION_KEY_COUNT + 4);
    #[doc(alias = "SaveDataTransferMac")]
    pub const SAVE_DATA_TRANSFER_MAC: Self = Self(KEY_AREA_ENCRYPTION_KEY_COUNT + 5);

    /// Returns the key that encrypts the key area of an archive.
    #[doc(alias = "GetKeyTypeValue")]
    pub const fn key_area(key_index: u8, key_generation: u8) -> Self {
        match key_index {
            KEY_AREA_ENCRYPTION_KEY_INDEX_ZERO_KEY => Self::ZERO_KEY,
            KEY_AREA_ENCRYPTION_KEY_INDEX_COUNT.. => Self::INVALID_KEY,
            _ => Self(
                KEY_AREA_ENCRYPTION_KEY_INDEX_COUNT as i32 * key_generation as i32
                    + key_index as i32,
            ),
        }
    }

    #[doc(alias = "IsInvalidKeyTypeValue")]
    pub const fn is_invalid(self) -> bool {
        self.0 < 0
    }
}

/// Uses the keys of the console for archives.
#[doc(alias(
    "KeyGenerationFunction",
    "DecryptAesCtrFunction",
    "VerifySign1Function"
))]
pub trait NcaCrypto: Send + Sync {
    /// Decrypts a key with the one that `key_type` names.
    fn generate_key(&self, encrypted_key: &AesKey, key_type: KeyType) -> AesKey;

    /// Decrypts `input` in CTR mode. Both buffers have the same size, a multiple of 16.
    #[doc(alias("DecryptAesCtr", "DecryptAesCtrForPreparedKey"))]
    fn decrypt_aes_ctr(&self, output: &mut [u8], input: &[u8], key: &AesCtrKey, iv: &Block);

    /// Checks the first signature of an archive. The generation of the key is at most
    /// [`HEADER_SIGN_1_KEY_GENERATION_MAX`].
    fn verify_sign_1(
        &self,
        signature: &[u8; NcaHeader::SIGNATURE_SIZE],
        message: &[u8],
        key_generation: u8,
    ) -> bool;
}

/// What decrypts the headers of an archive.
#[derive(Clone)]
pub enum NcaHeaderDecryption {
    /// The keys for data and tweaks. [`KeyType::NCA_HEADER_KEY_1`] and
    /// [`KeyType::NCA_HEADER_KEY_2`] have encrypted them.
    #[doc(alias = "header_encrypted_encryption_keys")]
    EncryptedKeys([AesKey; 2]),
    /// Hardware that has the keys. Then archives have no keys for AES in software either.
    #[doc(alias("decrypt_aes_xts_external", "encrypt_aes_xts_external"))]
    External(Arc<dyn XtsCipher>),
}

impl fmt::Debug for NcaHeaderDecryption {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::EncryptedKeys(_) => "EncryptedKeys",
            Self::External(_) => "External",
        })
    }
}

/// What a reader needs to open archives. The caller has to bring all keys.
#[derive(Clone)]
pub struct NcaCryptoConfiguration {
    pub crypto: Arc<dyn NcaCrypto>,
    #[doc(alias = "is_available_sw_key")]
    pub header_decryption: NcaHeaderDecryption,
    /// Whether headers may be there without encryption. Consoles for developers allow that.
    pub is_plaintext_header_available: bool,
}

impl fmt::Debug for NcaCryptoConfiguration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NcaCryptoConfiguration")
            .field("header_decryption", &self.header_decryption)
            .field(
                "is_plaintext_header_available",
                &self.is_plaintext_header_available,
            )
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_types() {
        assert_eq!(KeyType::key_area(0, 0), KeyType(0));
        assert_eq!(KeyType::key_area(2, 31), KeyType(95));
        assert_eq!(KeyType::key_area(3, 0), KeyType::INVALID_KEY);
        assert_eq!(KeyType::key_area(0xFF, 4), KeyType::ZERO_KEY);
        assert!(KeyType::ZERO_KEY.is_invalid());
        assert_eq!(KeyType::NCA_HEADER_KEY_1, KeyType(96));
    }
}
