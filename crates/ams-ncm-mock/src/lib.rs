// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What tests of the content manager need: storages in memory, content metas and other services. The
//! crate is empty on the console.

#![cfg_attr(any(target_os = "horizon", target_os = "none"), no_std)]
#![cfg(not(any(target_os = "horizon", target_os = "none")))]
#![forbid(unsafe_code)]

pub mod files;
pub mod platform;

use ams_ncm::meta::{Digest, PackagedContentInfo, PackagedContentMetaHeader};
use ams_ncm::{ContentInfo, ContentMetaHeap, ContentMetaInfo};
use ams_ncm_types::{ContentId, ContentMetaKey, ContentType, PlaceHolderId};
use bytemuck::{Pod, bytes_of, cast_slice};

/// Writes the content meta of a package.
#[derive(Clone, Debug, Default)]
pub struct PackagedMeta {
    pub header: PackagedContentMetaHeader,
    pub extended_header: Vec<u8>,
    pub contents: Vec<PackagedContentInfo>,
    pub content_metas: Vec<ContentMetaInfo>,
    pub extended_data: Vec<u8>,
    pub digest: Digest,
}

impl PackagedMeta {
    pub fn new(key: ContentMetaKey, extended_header: &impl Pod) -> Self {
        Self {
            header: PackagedContentMetaHeader {
                id: key.id,
                version: key.version,
                content_type: key.content_type,
                install_type: key.install_type,
                ..Default::default()
            },
            extended_header: bytes_of(extended_header).to_vec(),
            ..Default::default()
        }
    }

    pub fn build(&self) -> Vec<u8> {
        let header = PackagedContentMetaHeader {
            extended_header_size: self.extended_header.len() as u16,
            content_count: self.contents.len() as u16,
            content_meta_count: self.content_metas.len() as u16,
            ..self.header
        };
        [
            bytes_of(&header),
            &self.extended_header,
            cast_slice(&self.contents),
            cast_slice(&self.content_metas),
            &self.extended_data,
            &self.digest.0,
        ]
        .concat()
    }
}

pub fn content_id(number: u8) -> ContentId {
    ContentId([number; 16])
}

pub fn place_holder_id(number: u8) -> PlaceHolderId {
    PlaceHolderId([number; 16])
}

pub fn content_info(
    number: u8,
    size: u64,
    content_type: ContentType,
    id_offset: u8,
) -> ContentInfo {
    ContentInfo::new(
        content_id(number),
        size,
        ContentInfo::DEFAULT_ATTRIBUTES,
        content_type,
        id_offset,
    )
}

pub fn packaged_content(number: u8, size: u64, content_type: ContentType) -> PackagedContentInfo {
    PackagedContentInfo {
        digest: Digest([number; 32]),
        info: content_info(number, size, content_type, 0),
    }
}

/// Makes a heap for databases with this size.
pub fn meta_heap(size: usize) -> &'static ContentMetaHeap {
    let heap: &'static ContentMetaHeap = Box::leak(Box::default());
    heap.initialize(Box::leak(vec![0; size].into_boxed_slice()));
    heap
}
