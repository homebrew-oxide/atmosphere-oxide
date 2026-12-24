// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Lets the secure platform services decrypt archives.

use alloc::sync::Arc;
use core::fmt;

use ams_crypto::{Block, RsaKey, pss};
use ams_os::{Mutex, expect_success};
use ams_results::{Result, fs};
use ams_spl::{AccessKey, IvCtr, KeySlot, KeySource, PreparedKeyService, Spl};

use crate::aes_ctr::AesCtrKey;
use crate::cipher::AesKey;
use crate::crypto_configuration::{
    HEADER_SIGN_1_KEY_GENERATION_MAX, KEY_AREA_ENCRYPTION_KEY_COUNT,
    KEY_AREA_ENCRYPTION_KEY_INDEX_COUNT, KEY_GENERATION_MAX, KeyType, NcaCrypto,
    NcaCryptoConfiguration, NcaHeaderDecryption,
};
use crate::hash::Sha256;
use crate::nca_header::NcaHeader;

/// The public exponent of all keys for signatures.
#[doc(alias("header_1_sign_key_public_exponent", "AcidSignatureKeyPublicExponent"))]
#[doc(alias = "GetAcidSignatureKeyPublicExponent")]
pub const SIGNATURE_KEY_PUBLIC_EXPONENT: [u8; 3] = [1, 0, 1];

/// The modulus of a key with 2048 bits for signatures.
pub type SignatureKeyModulus = [u8; NcaHeader::SIGNATURE_SIZE];

/// The keys for archives, which every program has to get from its build. Consoles for developers have
/// other moduli than consoles that were sold.
#[derive(Clone)]
pub struct NcaKeys {
    /// The moduli of the keys for the first signature, one for each generation.
    #[doc(alias = "header_1_sign_key_moduli")]
    pub header_sign_1_key_moduli:
        [SignatureKeyModulus; HEADER_SIGN_1_KEY_GENERATION_MAX as usize + 1],
    /// The sources of the keys that encrypt key areas, for applications, ocean and the system.
    #[doc(alias = "key_area_encryption_key_source")]
    pub key_area_encryption_key_sources: [KeySource; KEY_AREA_ENCRYPTION_KEY_INDEX_COUNT as usize],
    /// The source of the key that encrypts the next two.
    pub header_encryption_key_source: KeySource,
    /// The keys for the headers.
    pub header_encrypted_encryption_keys: [AesKey; 2],
}

impl NcaKeys {
    /// Returns the configuration for readers. Only consoles for developers open archives whose headers
    /// are not encrypted.
    #[doc(alias = "GetNcaCryptoConfiguration")]
    pub fn configuration(
        &self,
        crypto: Arc<dyn NcaCrypto>,
        is_development: bool,
    ) -> NcaCryptoConfiguration {
        NcaCryptoConfiguration {
            crypto,
            header_decryption: NcaHeaderDecryption::EncryptedKeys(
                self.header_encrypted_encryption_keys,
            ),
            is_plaintext_header_available: is_development,
        }
    }
}

impl fmt::Debug for NcaKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NcaKeys").finish_non_exhaustive()
    }
}

/// The keys that sign programs. A program has to get the moduli from its build.
#[derive(Clone)]
pub struct AcidSignatureKeys {
    pub moduli: [SignatureKeyModulus; Self::GENERATION_MAX + 1],
}

impl AcidSignatureKeys {
    #[doc(alias = "NxAcidSignatureKeyGenerationMax")]
    pub const GENERATION_MAX: usize = 1;

    #[doc(alias = "IsValidSignatureKeyGeneration")]
    pub const fn is_valid_generation(key_generation: usize) -> bool {
        key_generation <= Self::GENERATION_MAX
    }

    /// Returns the modulus for a generation. They repeat behind the last one.
    #[doc(alias("GetAcidSignatureKeyModulus", "GetAcidSignatureKeyModulusSize"))]
    pub const fn modulus(&self, key_generation: usize) -> &SignatureKeyModulus {
        &self.moduli[key_generation % (Self::GENERATION_MAX + 1)]
    }
}

impl fmt::Debug for AcidSignatureKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AcidSignatureKeys").finish_non_exhaustive()
    }
}

#[doc(alias = "KeySlotCacheEntryCount")]
const KEY_SLOT_COUNT: usize = 3;

/// A key slot and the key in it.
#[doc(alias = "KeySlotCacheEntry")]
struct CachedKeySlot<S: PreparedKeyService> {
    slot: KeySlot<'static, S>,
    key: Option<AesCtrKey>,
}

/// Decrypts with the security engine. The keys of archives never leave the secure monitor, except for
/// those that [`generate_key`](NcaCrypto::generate_key) returns.
///
/// The functions of [`NcaCrypto`] abort if a service has an error, which they cannot return.
pub struct SplNcaCrypto<S: PreparedKeyService> {
    spl: &'static Spl<S>,
    header_sign_1_keys: [RsaKey<64>; HEADER_SIGN_1_KEY_GENERATION_MAX as usize + 1],
    key_area_keks: [AccessKey; KEY_AREA_ENCRYPTION_KEY_COUNT as usize],
    header_kek: AccessKey,
    /// The slot that was used last is the first one.
    #[doc(alias = "KeySlotCache")]
    key_slots: Mutex<[CachedKeySlot<S>; KEY_SLOT_COUNT]>,
}

impl<S: PreparedKeyService> SplNcaCrypto<S> {
    /// Prepares the keys of all generations, and takes three key slots.
    ///
    /// # Errors
    ///
    /// [`INVALID_ARGUMENT`](fs::INVALID_ARGUMENT) if a modulus cannot be one, or an error of the
    /// services.
    #[doc(alias = "SetUpKekAccessKeys")]
    pub fn new(spl: &'static Spl<S>, keys: &NcaKeys) -> Result<Self> {
        let [first, second] = &keys.header_sign_1_key_moduli;
        let sign_1_key = |modulus: &SignatureKeyModulus| {
            RsaKey::new(modulus, &SIGNATURE_KEY_PUBLIC_EXPONENT).map_err(|_| fs::INVALID_ARGUMENT)
        };
        let header_sign_1_keys = [sign_1_key(first)?, sign_1_key(second)?];

        let mut key_area_keks = [AccessKey::default(); KEY_AREA_ENCRYPTION_KEY_COUNT as usize];
        for generation in 0..KEY_GENERATION_MAX {
            for (index, source) in (0..).zip(&keys.key_area_encryption_key_sources) {
                // Generations that the console does not know yet fail.
                if let Ok(kek) = spl.generate_aes_kek(source, generation.into(), 0) {
                    key_area_keks[KeyType::key_area(index, generation).0 as usize] = kek;
                }
            }
        }
        let header_kek = spl.generate_aes_kek(&keys.header_encryption_key_source, 0, 0)?;
        let key_slot = || -> Result<_> {
            let slot = spl.allocate_aes_key_slot()?;
            Ok(CachedKeySlot { slot, key: None })
        };
        Ok(Self {
            spl,
            header_sign_1_keys,
            key_area_keks,
            header_kek,
            key_slots: Mutex::new([key_slot()?, key_slot()?, key_slot()?]),
        })
    }

    /// Returns the key that `key_type` names. Without such a key it is zero.
    #[doc(alias = "GetNcaKekAccessKey")]
    fn kek(&self, key_type: KeyType) -> AccessKey {
        match key_type {
            KeyType::NCA_HEADER_KEY_1 | KeyType::NCA_HEADER_KEY_2 => self.header_kek,
            KeyType(index) => {
                let kek = usize::try_from(index)
                    .ok()
                    .and_then(|index| self.key_area_keks.get(index));
                kek.copied().unwrap_or_default()
            }
        }
    }

    /// Forgets which keys are in the key slots, so that the next use loads them again.
    #[doc(alias = "InvalidateHardwareAesKey")]
    pub fn invalidate_hardware_aes_key(&self) {
        for slot in &mut *self.key_slots.lock() {
            slot.key = None;
        }
    }
}

impl<S: PreparedKeyService> fmt::Debug for SplNcaCrypto<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SplNcaCrypto")
            .field("spl", self.spl)
            .finish_non_exhaustive()
    }
}

impl<S: PreparedKeyService> NcaCrypto for SplNcaCrypto<S> {
    fn generate_key(&self, encrypted_key: &AesKey, key_type: KeyType) -> AesKey {
        let source = KeySource(*encrypted_key);
        expect_success(self.spl.generate_aes_key(&self.kek(key_type), &source)).0
    }

    fn decrypt_aes_ctr(&self, output: &mut [u8], input: &[u8], key: &AesCtrKey, iv: &Block) {
        let mut slots = self.key_slots.lock();
        let index = slots.iter().position(|slot| slot.key == Some(*key));
        let index = index.unwrap_or_else(|| {
            let last = &mut slots[KEY_SLOT_COUNT - 1];
            expect_success(match key {
                AesCtrKey::Internal {
                    encrypted_key,
                    key_index,
                    key_generation,
                } => {
                    let kek = self.kek(KeyType::key_area(*key_index, *key_generation));
                    last.slot.load_aes_key(&kek, &KeySource(*encrypted_key))
                }
                AesCtrKey::External(key) => last.slot.load_prepared_aes_key(&AccessKey(*key)),
            });
            last.key = Some(*key);
            KEY_SLOT_COUNT - 1
        });
        slots[..=index].rotate_right(1);
        expect_success(slots[0].slot.compute_ctr(output, input, &IvCtr(*iv)));
    }

    #[doc(alias("VerifySign1Prod", "VerifySign1Dev"))]
    fn verify_sign_1(
        &self,
        signature: &[u8; NcaHeader::SIGNATURE_SIZE],
        message: &[u8],
        key_generation: u8,
    ) -> bool {
        let key = self.header_sign_1_keys.get(usize::from(key_generation));
        key.is_some_and(|key| pss::verify_message::<Sha256, 64>(key, signature, message))
    }
}
