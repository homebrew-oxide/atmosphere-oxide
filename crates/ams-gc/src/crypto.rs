// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use ams_crypto::{
    BlockCipher, CbcDecryptor, CbcEncryptor, CcmDecryptor, Ctr, RsaKey, Sha256, clear,
    constant_time_eq, pkcs1,
};
use ams_results::{Result, fs};
use bytemuck::{Pod, Zeroable, bytes_of, cast_slice_mut};

use crate::types::{
    Ca10Certificate, CardHeader, CardHeaderWithSignature, CardInitialData, T1CardCertificate,
};

#[cfg(not(all(target_feature = "aes", target_feature = "sha2")))]
use ams_crypto::Aes128;
#[cfg(all(target_feature = "aes", target_feature = "sha2"))]
use ams_crypto_arm64::Aes128;

/// The size of RSA moduli in bytes.
#[doc(alias = "GcRsaKeyLength")]
pub const RSA_SIZE: usize = 0x100;

#[doc(alias = "GcTitleKeyKekIndexMax")]
pub const TITLE_KEY_KEK_COUNT: usize = 0x10;

#[doc(alias = "LibraryEmbeddedCaPublicExponent")]
const PUBLIC_EXPONENT: [u8; 3] = [1, 0, 1];

/// The keys of the system for game cards.
///
/// They are different for retail and development consoles. Whoever builds the program has to
/// provide them.
#[derive(Clone, Copy)]
pub struct KeySources {
    /// Verifies a [`T1CardCertificate`].
    #[doc(alias = "LibraryEmbeddedCa9Modulus")]
    pub ca9_modulus: [u8; RSA_SIZE],
    /// Verifies a [`CardHeader`].
    #[doc(alias = "LibraryEmbeddedCa10Modulus")]
    pub ca10_modulus: [u8; RSA_SIZE],
    /// Verifies a [`Ca10Certificate`].
    #[doc(alias = "LibraryEmbeddedCa10CertificateModulus")]
    pub ca10_certificate_modulus: [u8; RSA_SIZE],
    #[doc(alias = "LibraryEmbeddedCardHeaderKey")]
    pub card_header_key: [u8; 0x10],
    /// The encrypted [`LibraryKeys`].
    #[doc(alias = "LibraryEmbeddedConcatenatedGcKeys")]
    pub library_keys: [u8; 0x70],
    #[doc(alias = "LibraryEmbeddedSplEncryptedKek")]
    pub library_kek_source: [u8; 0x10],
    #[doc(alias = "LibraryEmbeddedIvForKek")]
    pub library_keys_iv: [u8; 0x10],
}

impl fmt::Debug for KeySources {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeySources").finish_non_exhaustive()
    }
}

/// Keys for the messages between the system and the game card reader.
#[doc(alias = "ConcatenatedGcLibraryEmbeddedKeys")]
#[derive(Clone, Copy, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct LibraryKeys {
    #[doc(alias = "enc_hmac_key_for_cv")]
    pub hmac_key_for_cv: [u8; 0x20],
    #[doc(alias = "enc_hmac_key_for_key_and_iv")]
    pub hmac_key_for_key_and_iv: [u8; 0x20],
    #[doc(alias = "enc_cv_constant_value")]
    pub cv_constant_value: [u8; 0x10],
    #[doc(alias = "enc_rsa_oaep_label_hash")]
    pub rsa_oaep_label_hash: [u8; 0x20],
}

const _: () = assert!(size_of::<LibraryKeys>() == 0x70);

impl fmt::Debug for LibraryKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LibraryKeys").finish_non_exhaustive()
    }
}

/// Decrypts [`KeySources::library_keys`].
///
/// `decrypt_aes_key` gets a key source, a key generation and an option, and is
/// `Spl::decrypt_aes_key` on the console.
#[doc(alias("SetLibraryEmbeddedKeys", "DecryptoEmbeddedKeys"))]
pub fn decrypt_library_keys(
    keys: &KeySources,
    decrypt_aes_key: impl FnOnce(&[u8; 0x10], i32, u32) -> Result<[u8; 0x10]>,
) -> Result<LibraryKeys> {
    const KEY_GENERATION: i32 = 4;

    let mut kek = decrypt_aes_key(&keys.library_kek_source, KEY_GENERATION, 0)
        .map_err(|_| fs::GAME_CARD_SPL_DECRYPT_AES_KEY_FAILURE)?;
    let mut library_keys = keys.library_keys;
    Ctr::new(Aes128::new(&kek), &keys.library_keys_iv).apply(&mut library_keys);
    clear(&mut kek);
    Ok(bytemuck::pod_read_unaligned(&library_keys))
}

/// Verifies and decrypts what comes from game cards.
#[doc(alias("GcCrypto", "EmbeddedDataHolder"))]
#[derive(Debug)]
pub struct GameCardCrypto {
    keys: KeySources,
    title_key_keks: TitleKeyKeks,
}

struct TitleKeyKeks([[u8; 0x10]; TITLE_KEY_KEK_COUNT]);

impl fmt::Debug for TitleKeyKeks {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TitleKeyKeks").finish_non_exhaustive()
    }
}

impl GameCardCrypto {
    pub const fn new(keys: KeySources) -> Self {
        Self {
            keys,
            title_key_keks: TitleKeyKeks([[0; 0x10]; TITLE_KEY_KEK_COUNT]),
        }
    }

    /// Sets a key for [`Self::decrypt_card_initial_data`]. The system does not have them.
    ///
    /// # Panics
    ///
    /// Panics if `index` is not less than [`TITLE_KEY_KEK_COUNT`].
    #[doc(alias = "SetLibraryTitleKeyKek")]
    pub fn set_title_key_kek(&mut self, index: usize, kek: [u8; 0x10]) {
        self.title_key_keks.0[index] = kek;
    }

    /// Checks the signature of a header with `modulus`, or with the one of the system.
    pub fn verify_card_header(
        &self,
        header: &CardHeaderWithSignature,
        modulus: Option<&[u8; RSA_SIZE]>,
    ) -> Result {
        let modulus = modulus.unwrap_or(&self.keys.ca10_modulus);
        if !verify(modulus, &header.signature, bytes_of(&header.data)) {
            return Err(fs::GAME_CARD_INVALID_CARD_HEADER);
        }
        Ok(())
    }

    pub fn verify_t1_card_certificate(&self, certificate: &T1CardCertificate) -> Result {
        let message = &bytes_of(certificate)[RSA_SIZE..][..0x100];
        if !verify(&self.keys.ca9_modulus, &certificate.signature, message) {
            return Err(fs::GAME_CARD_INVALID_T1_CARD_CERTIFICATE);
        }
        Ok(())
    }

    pub fn verify_ca10_certificate(&self, certificate: &Ca10Certificate) -> Result {
        let message = &bytes_of(certificate)[RSA_SIZE..];
        if !verify(
            &self.keys.ca10_certificate_modulus,
            &certificate.signature,
            message,
        ) {
            return Err(fs::GAME_CARD_INVALID_CA10_CERTIFICATE);
        }
        Ok(())
    }

    /// Encrypts [`CardHeader::encrypted_data`].
    pub fn encrypt_card_header(&self, header: &mut CardHeader) {
        let blocks = cast_slice_mut(core::slice::from_mut(&mut header.encrypted_data));
        CbcEncryptor::new(
            Aes128::new(&self.keys.card_header_key),
            &reversed(header.iv),
        )
        .encrypt_blocks(blocks);
    }

    /// Decrypts [`CardHeader::encrypted_data`].
    pub fn decrypt_card_header(&self, header: &mut CardHeader) {
        let blocks = cast_slice_mut(core::slice::from_mut(&mut header.encrypted_data));
        CbcDecryptor::new(
            Aes128::new(&self.keys.card_header_key),
            &reversed(header.iv),
        )
        .decrypt_blocks(blocks);
    }

    /// Returns the title key of a card.
    pub fn decrypt_card_initial_data(
        &self,
        data: &CardInitialData,
        kek_index: usize,
    ) -> Result<[u8; 0x10]> {
        let kek = (self.title_key_keks.0.get(kek_index))
            .filter(|kek| !constant_time_eq(*kek, &[0; 0x10]))
            .ok_or(fs::GAME_CARD_PRECONDITION_VIOLATION)?;
        if data.padding.iter().any(|&byte| byte != 0) {
            return Err(fs::GAME_CARD_INITIAL_NOT_FILLED_WITH_ZERO);
        }

        let payload = &data.payload;
        let mut key = [0; 0x10];
        key.copy_from_slice(&bytes_of(payload)[..0x10]);
        Aes128::new(kek).decrypt_block(&mut key);

        let cipher = Aes128::new(&key);
        clear(&mut key);
        let mut title_key = [0; 0x10];
        let mut mac = [0; 0x10];
        let size = payload.auth_data.len() as u64;
        let mut ccm = CcmDecryptor::new(&cipher, &payload.auth_nonce, 0, size, mac.len());
        ccm.update(&mut title_key, &payload.auth_data);
        ccm.finish(&mut mac);
        if !constant_time_eq(&mac, &payload.auth_mac) {
            clear(&mut title_key);
            return Err(fs::GAME_CARD_KEK_INDEX_MISMATCH);
        }
        Ok(title_key)
    }
}

fn verify(modulus: &[u8; RSA_SIZE], signature: &[u8; RSA_SIZE], message: &[u8]) -> bool {
    RsaKey::<64>::new(modulus, &PUBLIC_EXPONENT)
        .is_ok_and(|key| pkcs1::verify_message::<Sha256, 64>(&key, signature, message))
}

fn reversed(mut iv: [u8; 0x10]) -> [u8; 0x10] {
    iv.reverse();
    iv
}
