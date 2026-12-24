// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What describes contents before they are installed.

use core::fmt;

use ams_crypto::{Digest as _, Sha256Context};
use ams_ncm_types::{
    ContentId, ContentMetaType, ContentType, PlaceHolderId, StorageId, open_enums,
};
use bytemuck::{Pod, Zeroable};

use crate::ContentInfo;
use crate::hash::Sha256;

/// The SHA-256 of a content.
#[derive(Clone, Copy, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(transparent)]
pub struct Digest(pub [u8; 0x20]);

impl fmt::Debug for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Digest(")?;
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))?;
        f.write_str(")")
    }
}

/// A content of a package.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct PackagedContentInfo {
    pub digest: Digest,
    pub info: ContentInfo,
}

open_enums! {
    /// How far a content is.
    pub struct InstallState(u8) {
        NOT_PREPARED = 0,
        PREPARED = 1,
        INSTALLED = 2,
        ALREADY_EXISTS = 3,
    }
}

const BLOCK_SIZE: usize = 0x40;

/// A content of an unfinished installation. It has the state of the hash, so that the installation
/// can go on after a restart.
#[derive(Clone, Copy, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct InstallContentInfo {
    pub digest: Digest,
    intermediate_hash: [u32; 8],
    bits_consumed: u64,
    buffered_data: [u8; BLOCK_SIZE],
    buffered_data_size: u64,
    pub info: ContentInfo,
    pub place_holder_id: PlaceHolderId,
    pub meta_type: ContentMetaType,
    pub install_state: InstallState,
    raw_verify_digest: u8,
    pub storage_id: StorageId,
    raw_is_temporary: u8,
    raw_is_sha256_calculated: u8,
    padding: [u8; 2],
    /// How much of the content is in the placeholder.
    #[doc(alias = "GetSizeWritten")]
    pub written: i64,
}

const _: () = {
    assert!(size_of::<PackagedContentInfo>() == 0x38);
    assert!(size_of::<InstallContentInfo>() == 0xC8);
    assert!(core::mem::offset_of!(InstallContentInfo, info) == 0x90);
    assert!(core::mem::offset_of!(InstallContentInfo, written) == 0xC0);
};

impl InstallContentInfo {
    /// Describes a content whose hash nobody knows.
    #[doc(alias = "Make")]
    pub fn new(info: ContentInfo, meta_type: ContentMetaType) -> Self {
        Self {
            info,
            meta_type,
            ..Self::zeroed()
        }
    }

    /// Describes a content of a package, whose hash is checked during the installation.
    #[doc(alias = "Make")]
    pub fn from_package(info: &PackagedContentInfo, meta_type: ContentMetaType) -> Self {
        Self {
            digest: info.digest,
            raw_verify_digest: 1,
            ..Self::new(info.info, meta_type)
        }
    }

    #[doc(alias = "GetId")]
    pub const fn content_id(&self) -> ContentId {
        self.info.content_id
    }

    #[doc(alias = "GetType")]
    pub const fn content_type(&self) -> ContentType {
        self.info.content_type
    }

    #[doc(alias = "GetSize")]
    pub const fn size(&self) -> u64 {
        self.info.size()
    }

    /// Returns whether the content must have the hash in `digest`.
    pub const fn verify_digest(&self) -> bool {
        self.raw_verify_digest != 0
    }

    pub const fn set_verify_digest(&mut self, verify_digest: bool) {
        self.raw_verify_digest = verify_digest as u8;
    }

    pub const fn is_temporary(&self) -> bool {
        self.raw_is_temporary != 0
    }

    pub const fn set_temporary(&mut self, is_temporary: bool) {
        self.raw_is_temporary = is_temporary as u8;
    }

    /// Returns whether the saved hash covers what is written.
    pub const fn is_sha256_calculated(&self) -> bool {
        self.raw_is_sha256_calculated != 0
    }

    pub const fn set_sha256_calculated(&mut self, is_calculated: bool) {
        self.raw_is_sha256_calculated = is_calculated as u8;
    }

    /// Returns the saved hash.
    pub fn sha256(&self) -> Sha256 {
        let mut hash = Sha256::from_context(&Sha256Context {
            intermediate_hash: self.intermediate_hash,
            bits_consumed: self.bits_consumed,
        });
        let size = usize::try_from(self.buffered_data_size).unwrap_or(BLOCK_SIZE);
        hash.update(&self.buffered_data[..size.min(BLOCK_SIZE)]);
        hash
    }

    pub fn save_sha256(&mut self, hash: &Sha256) {
        let context = hash.context();
        self.intermediate_hash = context.intermediate_hash;
        self.bits_consumed = context.bits_consumed;
        let data = hash.buffered_data();
        self.buffered_data[..data.len()].copy_from_slice(data);
        self.buffered_data_size = data.len() as u64;
    }
}

impl fmt::Debug for InstallContentInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InstallContentInfo")
            .field("info", &self.info)
            .field("place_holder_id", &self.place_holder_id)
            .field("meta_type", &self.meta_type)
            .field("install_state", &self.install_state)
            .field("storage_id", &self.storage_id)
            .field("written", &self.written)
            .finish_non_exhaustive()
    }
}
