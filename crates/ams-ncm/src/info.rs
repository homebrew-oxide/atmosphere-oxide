// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What describes contents in messages and in the database.

use ams_fs::ContentAttributes;
use ams_ncm_types::{ContentId, ContentMetaKey, ContentMetaType, ContentType};
use ams_sf::values;
use bitflags::bitflags;
use bytemuck::{Pod, Zeroable};

/// A content file of a set of contents.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct ContentInfo {
    #[doc(alias = "GetId")]
    pub content_id: ContentId,
    size_low: u32,
    size_high: u8,
    raw_attributes: u8,
    #[doc(alias = "GetType")]
    pub content_type: ContentType,
    /// Tells apart several contents with the same type, such as programs of one application.
    #[doc(alias = "GetIdOffset")]
    pub id_offset: u8,
}

impl ContentInfo {
    pub const DEFAULT_ATTRIBUTES: ContentAttributes = ContentAttributes::empty();

    /// Describes a content. The upper 24 bits of the size get lost.
    #[doc(alias = "Make")]
    pub const fn new(
        content_id: ContentId,
        size: u64,
        attributes: ContentAttributes,
        content_type: ContentType,
        id_offset: u8,
    ) -> Self {
        Self {
            content_id,
            size_low: size as u32,
            size_high: (size >> 32) as u8,
            raw_attributes: attributes.bits(),
            content_type,
            id_offset,
        }
    }

    #[doc(alias = "GetSize")]
    pub const fn size(&self) -> u64 {
        (self.size_high as u64) << 32 | self.size_low as u64
    }

    #[doc(alias = "GetContentAttributes")]
    pub const fn attributes(&self) -> ContentAttributes {
        ContentAttributes::from_bits_retain(self.raw_attributes)
            .intersection(ContentAttributes::ALL)
    }
}

bitflags! {
    /// What a set of contents of the system is like.
    #[doc(alias = "ContentMetaAttribute")]
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
    #[repr(transparent)]
    pub struct ContentMetaAttributes: u8 {
        const INCLUDES_EX_FAT_DRIVER = 1 << 0;
        /// The console does not have to restart after an update of the contents.
        const REBOOTLESS = 1 << 1;
        const COMPACTED = 1 << 2;
        const _ = !0;
    }
}

/// A set of contents that belongs to a system update.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct ContentMetaInfo {
    pub id: u64,
    pub version: u32,
    pub content_type: ContentMetaType,
    pub attributes: ContentMetaAttributes,
    padding: [u8; 2],
}

impl ContentMetaInfo {
    #[doc(alias = "Make")]
    pub const fn new(
        id: u64,
        version: u32,
        content_type: ContentMetaType,
        attributes: ContentMetaAttributes,
    ) -> Self {
        Self {
            id,
            version,
            content_type,
            attributes,
            padding: [0; 2],
        }
    }

    #[doc(alias = "ToKey")]
    pub const fn key(&self) -> ContentMetaKey {
        ContentMetaKey::new(self.id, self.version, self.content_type)
    }
}

/// The ticket that a content needs, with the generation of the key for it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Pod, Zeroable)]
#[repr(C)]
pub struct RightsId {
    pub id: ams_fs::RightsId,
    pub key_generation: u8,
    reserved: [u8; 7],
}

impl RightsId {
    pub const fn new(id: ams_fs::RightsId, key_generation: u8) -> Self {
        Self {
            id,
            key_generation,
            reserved: [0; 7],
        }
    }
}

const _: () = {
    assert!(size_of::<ContentInfo>() == 0x18);
    assert!(size_of::<ContentMetaInfo>() == 0x10);
    assert!(size_of::<RightsId>() == 0x18);
};

values!(
    ContentInfo,
    ContentMetaAttributes,
    ContentMetaInfo,
    RightsId
);
