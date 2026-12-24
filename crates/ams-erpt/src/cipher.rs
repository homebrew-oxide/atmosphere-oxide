// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Encryption of fields that only the owner of a private key may read.

use core::fmt;

use ams_crypto::{Aes128, Ctr, RsaKey, Sha256, oaep, sha256};
use ams_fs::try_buffer;
use ams_results::{Result, erpt};
use bytemuck::{Pod, Zeroable};

use crate::format::{Output, write_bytes_field, write_field, write_map_header};
use crate::{ContextRecord, FieldEntry, FieldId, FieldType, Platform};

/// The RSA key for the keys of reports, in big endian.
#[doc(alias("GetPublicKeyModulus", "GetPublicKeyExponent"))]
#[derive(Clone, Copy)]
pub struct PublicKey {
    pub modulus: [u8; 0x100],
    pub exponent: [u8; 3],
}

impl fmt::Debug for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PublicKey").finish_non_exhaustive()
    }
}

const BLOCK_SIZE: usize = 0x10;

/// In front of an encrypted array.
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Header {
    magic: [u8; 4],
    field_type: u32,
    element_count: u32,
    reserved: u32,
}

const MAGIC: [u8; 4] = *b"CRPT";

/// Writes the fields of a report.
pub(crate) struct Cipher<'a> {
    output: &'a mut dyn Output,
    platform: &'a dyn Platform,
    /// The key, the counter and a block that is not used.
    key: [[u8; BLOCK_SIZE]; 3],
    is_key_used: bool,
}

impl<'a> Cipher<'a> {
    /// Starts a report with a number of fields.
    #[doc(alias = "Begin")]
    pub fn new(
        output: &'a mut dyn Output,
        platform: &'a dyn Platform,
        field_count: usize,
    ) -> Result<Self> {
        let mut key = [[0; BLOCK_SIZE]; 3];
        platform.fill_random(key.as_flattened_mut());
        // The key of the report is a field too.
        write_map_header(output, field_count + 1)?;
        Ok(Self {
            output,
            platform,
            key,
            is_key_used: false,
        })
    }

    #[doc(alias = "AddCategoryToReport")]
    pub fn write_record(&mut self, record: &ContextRecord) -> Result {
        for field in record.fields() {
            let is_encrypted = field.id.info().is_some_and(|info| info.is_encrypted);
            match record.array(field) {
                Some(data) if is_encrypted => self.write_encrypted(field, data)?,
                data => write_field(self.output, field, data.unwrap_or_default())?,
            }
        }
        Ok(())
    }

    #[doc(alias = "EncryptArray")]
    fn write_encrypted(&mut self, field: &FieldEntry, data: &[u8]) -> Result {
        let element_size = match field.field_type {
            FieldType::U32_ARRAY | FieldType::I32_ARRAY => 4,
            FieldType::U64_ARRAY | FieldType::I64_ARRAY => 8,
            _ => 1,
        };
        let element_count = data.len() / element_size;
        let data = &data[..element_count * element_size];
        let encrypted_size = data.len().next_multiple_of(BLOCK_SIZE);

        const HEADER_SIZE: usize = size_of::<Header>();
        let mut buffer = try_buffer(HEADER_SIZE + encrypted_size, erpt::OUT_OF_MEMORY)?;
        let header = Header {
            magic: MAGIC,
            field_type: field.field_type.0.into(),
            element_count: element_count as u32,
            reserved: 0,
        };
        buffer[..HEADER_SIZE].copy_from_slice(bytemuck::bytes_of(&header));
        buffer[HEADER_SIZE..][..data.len()].copy_from_slice(data);

        let [key, counter, _] = &self.key;
        Ctr::new(Aes128::new(key), counter).apply(&mut buffer[HEADER_SIZE..]);
        self.is_key_used = true;

        // Upstream counts the size of a pointer for the header, so the last eight bytes are missing.
        let size = size_of::<u64>() + encrypted_size;
        write_bytes_field(self.output, field.id, &buffer[..size])
    }

    /// Writes the key of the report, encrypted for the owner of the private key.
    ///
    /// Without a public key nobody can read the encrypted fields.
    #[doc(alias = "End")]
    pub fn finish(self, public_key: Option<&PublicKey>) -> Result {
        let mut encrypted_key = [0; 0x100];
        if !self.is_key_used {
            return write_bytes_field(self.output, FieldId::CIPHER_KEY, &encrypted_key[..1]);
        }
        if let Some(public_key) = public_key {
            let key = RsaKey::<0x40>::new(&public_key.modulus, &public_key.exponent)
                .map_err(|_| erpt::INVALID_ARGUMENT)?;
            let mut seed = [0; 0x20];
            self.platform.fill_random(&mut seed);
            let message = self.key.as_flattened();
            oaep::encrypt::<Sha256, _>(&key, &mut encrypted_key, message, &sha256(&[]), &seed)
                .map_err(|_| erpt::INVALID_ARGUMENT)?;
        }
        write_bytes_field(self.output, FieldId::CIPHER_KEY, &encrypted_key)
    }
}

impl Drop for Cipher<'_> {
    fn drop(&mut self) {
        ams_crypto::clear(self.key.as_flattened_mut());
    }
}
