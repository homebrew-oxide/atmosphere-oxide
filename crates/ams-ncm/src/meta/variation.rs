// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Extended data of system updates, which can differ between kinds of consoles.

use ams_ncm_types::open_enums;
use ams_results::{Result, ncm};
use bytemuck::{Pod, Zeroable, pod_read_unaligned};

use crate::ContentMetaInfo;

/// A kind of console.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(transparent)]
pub struct FirmwareVariationId(pub u32);

/// What a system update installs on a kind of console.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct FirmwareVariationInfo {
    raw_refer_to_base: u8,
    padding: [u8; 3],
    pub content_meta_count: u32,
    reserved: [u8; 0x18],
}

impl FirmwareVariationInfo {
    pub const fn new(refer_to_base: bool, content_meta_count: u32) -> Self {
        Self {
            raw_refer_to_base: refer_to_base as u8,
            padding: [0; 3],
            content_meta_count,
            reserved: [0; 0x18],
        }
    }

    /// Returns whether the update installs what the content meta itself lists.
    pub const fn refer_to_base(&self) -> bool {
        self.raw_refer_to_base != 0
    }
}

const HEADER_SIZE: usize = 8;
const ID_SIZE: usize = size_of::<FirmwareVariationId>();
const INFO_SIZE: usize = size_of::<FirmwareVariationInfo>();

const _: () = assert!(INFO_SIZE == 0x20);

open_enums! {
    struct Version(u32) {
        /// All kinds of consoles get what the content meta lists.
        SAME_FOR_ALL = 1,
    }
}

/// Reads the extended data of a system update.
#[doc(alias = "SystemUpdateMetaExtendedDataHeader")]
#[derive(Clone, Copy, Debug)]
pub struct SystemUpdateMetaExtendedDataReader<'a> {
    data: &'a [u8],
    version: Version,
    variation_count: usize,
}

impl<'a> SystemUpdateMetaExtendedDataReader<'a> {
    pub fn new(data: &'a [u8]) -> Result<Self> {
        let (header, data) = data
            .split_first_chunk::<HEADER_SIZE>()
            .ok_or(ncm::INVALID_CONTENT_META_FILE_SIZE)?;
        let [version, variation_count]: [u32; 2] = pod_read_unaligned(header);
        Ok(Self {
            data,
            version: Version(version),
            variation_count: variation_count as usize,
        })
    }

    fn read<T: Pod>(&self, offset: usize) -> Result<T> {
        self.data
            .get(offset..)
            .and_then(|data| data.get(..size_of::<T>()))
            .map(pod_read_unaligned)
            .ok_or(ncm::INVALID_CONTENT_META_FILE_SIZE)
    }

    #[doc(alias = "GetFirmwareVariationCount")]
    pub const fn variation_count(&self) -> usize {
        self.variation_count
    }

    #[doc(alias = "GetFirmwareVariationId")]
    pub fn variation_id(&self, index: usize) -> Result<FirmwareVariationId> {
        if index >= self.variation_count {
            return Err(ncm::INVALID_FIRMWARE_VARIATION);
        }
        self.read(index * ID_SIZE)
    }

    #[doc(alias = "GetFirmwareVariationInfo")]
    pub fn variation_info(&self, index: usize) -> Result<FirmwareVariationInfo> {
        if index >= self.variation_count {
            return Err(ncm::INVALID_FIRMWARE_VARIATION);
        }
        self.read(self.variation_count * ID_SIZE + index * INFO_SIZE)
    }

    /// Returns whether a kind of console gets what the content meta itself lists.
    pub fn refers_to_base(&self, index: usize) -> Result<bool> {
        Ok(self.version == Version::SAME_FOR_ALL || self.variation_info(index)?.refer_to_base())
    }

    /// Returns what a kind of console gets.
    #[doc(alias = "GetContentMetaInfoList")]
    pub fn content_metas(
        &self,
        index: usize,
    ) -> Result<impl ExactSizeIterator<Item = ContentMetaInfo> + 'a> {
        let count = self.variation_info(index)?.content_meta_count as usize;
        let mut preceding = 0;
        for index in 0..index {
            preceding += self.variation_info(index)?.content_meta_count as usize;
        }
        let start = self.variation_count * (ID_SIZE + INFO_SIZE);
        let size = size_of::<ContentMetaInfo>();
        let data = self
            .data
            .get(start + preceding * size..)
            .and_then(|data| data.get(..count * size))
            .ok_or(ncm::INVALID_CONTENT_META_FILE_SIZE)?;
        Ok(data.chunks_exact(size).map(pod_read_unaligned))
    }
}
