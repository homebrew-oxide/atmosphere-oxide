// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Keys that the monitor keeps for later calls.

use ams_exo_boot::{key_generation, key_slots};
use ams_exo_se::{AesBlock, AesKeySlot, KeySize, RSA_SIZE, RsaKeySlot};

use crate::Monitor;
use crate::platform::Platform;

pub(crate) const RSA_PUBLIC_EXPONENT: [u8; 4] = [0x00, 0x01, 0x00, 0x01];

/// An RSA key that the normal world can import. It never gets the private
/// exponent back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportRsaKey {
    Lotus,
    EsDrmCert,
    Ssl,
    EsClientCert,
}

impl ImportRsaKey {
    pub const COUNT: usize = 4;
}

/// A modulus from the normal world. It is provisional until it is known to
/// belong to the private exponent.
#[derive(Clone, Copy)]
pub(crate) struct RsaModulus {
    value: [u8; RSA_SIZE],
    is_committed: bool,
}

impl RsaModulus {
    pub const EMPTY: Self = Self {
        value: [0; RSA_SIZE],
        is_committed: false,
    };
}

impl core::fmt::Debug for RsaModulus {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("RsaModulus")
            .field("is_committed", &self.is_committed)
            .finish_non_exhaustive()
    }
}

impl<P: Platform> Monitor<P> {
    /// Replaces a private exponent. The old modulus is gone after that.
    #[doc(alias = "ImportRsaKeyExponent")]
    pub(crate) fn import_rsa_exponent(&mut self, key: ImportRsaKey, exponent: &[u8; RSA_SIZE]) {
        self.rsa_moduli[key as usize] = RsaModulus::EMPTY;
        self.context.rsa_private_exponents[key as usize] = *exponent;
    }

    #[doc(alias = "ImportRsaKeyModulusProvisionally")]
    pub(crate) fn import_rsa_modulus(&mut self, key: ImportRsaKey, modulus: &[u8; RSA_SIZE]) {
        self.rsa_moduli[key as usize].value = *modulus;
    }

    #[doc(alias = "CommitRsaKeyModulus")]
    pub(crate) fn commit_rsa_modulus(&mut self, key: ImportRsaKey) {
        self.rsa_moduli[key as usize].is_committed = true;
    }

    /// Returns false if the modulus is still provisional.
    #[doc(alias = "LoadRsaKey")]
    #[must_use]
    pub(crate) fn load_rsa_key(&mut self, slot: RsaKeySlot, key: ImportRsaKey) -> bool {
        let is_committed = self.rsa_moduli[key as usize].is_committed;
        if is_committed {
            self.load_provisional_rsa_key(slot, key);
        }
        is_committed
    }

    #[doc(alias = "LoadProvisionalRsaKey")]
    pub(crate) fn load_provisional_rsa_key(&mut self, slot: RsaKeySlot, key: ImportRsaKey) {
        let modulus = &self.rsa_moduli[key as usize].value;
        let exponent = &self.context.rsa_private_exponents[key as usize];
        self.devices.engine.set_rsa_key(slot, modulus, exponent);
    }

    #[doc(alias = "LoadProvisionalRsaPublicKey")]
    pub(crate) fn load_provisional_rsa_public_key(&mut self, slot: RsaKeySlot, key: ImportRsaKey) {
        let modulus = &self.rsa_moduli[key as usize].value;
        self.devices
            .engine
            .set_rsa_key(slot, modulus, &RSA_PUBLIC_EXPONENT);
    }

    /// Encrypts a key so that it can stay in memory.
    fn seal_key(&mut self, key: &AesBlock) -> AesBlock {
        self.devices.engine.encrypt_aes_block(
            key_slots::RANDOM_FOR_KEY_STORAGE_WRAP,
            KeySize::Bits128,
            key,
        )
    }

    fn load_sealed_key(&mut self, slot: AesKeySlot, key: &AesBlock) {
        self.devices.engine.set_encrypted_aes_key(
            slot,
            key_slots::RANDOM_FOR_KEY_STORAGE_WRAP,
            KeySize::Bits128,
            key,
        );
    }

    #[doc(alias = "SetMasterKey")]
    pub(crate) fn set_master_key(&mut self, generation: usize, key: &AesBlock) {
        self.context.sealed_master_keys[generation] = self.seal_key(key);
    }

    #[doc(alias = "LoadMasterKey")]
    pub(crate) fn load_master_key(&mut self, slot: AesKeySlot, generation: usize) {
        let key = self.context.sealed_master_keys[generation];
        self.load_sealed_key(slot, &key);
    }

    /// The first generation with its own device master key is 4.0.0.
    #[doc(alias = "SetDeviceMasterKey")]
    pub(crate) fn set_device_master_key(&mut self, generation: usize, key: &AesBlock) {
        self.context.sealed_device_keys[generation - key_generation::V4_0_0] = self.seal_key(key);
    }

    #[doc(alias = "LoadDeviceMasterKey")]
    pub(crate) fn load_device_master_key(&mut self, slot: AesKeySlot, generation: usize) {
        let index = generation.saturating_sub(key_generation::V4_0_0);
        let key = self.context.sealed_device_keys[index];
        self.load_sealed_key(slot, &key);
    }
}
