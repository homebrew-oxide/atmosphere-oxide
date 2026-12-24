// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use ams_crypto::{Digest, Md5};
use ams_sf::values;
use bytemuck::{Pod, Zeroable, bytes_of};

/// The only version of profiles and metadata that the server takes.
#[doc(alias("ProfileFormatVersion", "IsValidProfileFormatVersion"))]
pub const FORMAT_VERSION: u32 = 1;

const MAX_ENTRIES: usize = (0x4000 - 0x30) / size_of::<ProfileDataEntry>();
const MAX_PROFILES: usize = 50;

/// The start of the hash of a name. Profiles and their values only have such names.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
#[repr(transparent)]
pub struct HashKey(pub [u8; 7]);

const _: () = assert!(size_of::<HashKey>() == 7);

values!(HashKey);

impl fmt::Display for HashKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl fmt::Debug for HashKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "HashKey({self})")
    }
}

/// The type of a value in a profile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
#[repr(transparent)]
pub struct ValueType(pub u8);

impl ValueType {
    pub const BYTE: Self = Self(0);
    pub const U32: Self = Self(1);
    pub const S32: Self = Self(2);
    pub const U64: Self = Self(3);
    pub const S64: Self = Self(4);
}

values!(ValueType);

/// A value of a profile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct ProfileDataEntry {
    pub key: HashKey,
    pub value_type: ValueType,
    /// Smaller types use the low bits.
    pub value: u64,
}

const _: () = assert!(size_of::<ProfileDataEntry>() == 0x10);

/// The values of a profile, as they are in its file.
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct ProfileData {
    pub num_entries: u32,
    pub unknown_04: [u8; 0xC],
    pub unknown_10: [u8; 0x20],
    pub entries: [ProfileDataEntry; MAX_ENTRIES],
}

const _: () = assert!(size_of::<ProfileData>() == 0x4000);

impl ProfileData {
    /// Returns the entries that are in use.
    pub fn entries(&self) -> &[ProfileDataEntry] {
        &self.entries[..(self.num_entries as usize).min(MAX_ENTRIES)]
    }
}

impl fmt::Debug for ProfileData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.entries()).finish()
    }
}

#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct ProfilePayloadHeader {
    /// The name of the profile.
    pub profile: HashKey,
    /// Changes with the values of the profile.
    pub revision: HashKey,
    pub unknown_0e: [u8; 2],
    pub version: u32,
    pub unknown_14: [u8; 0x1C],
}

const _: () = assert!(size_of::<ProfilePayloadHeader>() == 0x30);

/// A profile as the background agent sends it.
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct ProfilePayload {
    pub header: ProfilePayloadHeader,
    pub hash: [u8; Md5::HASH_SIZE],
    pub data: ProfileData,
    pub unknown_4040: [u8; 0x3C0],
}

const _: () = assert!(size_of::<ProfilePayload>() == 0x4400);

impl ProfilePayload {
    /// Returns the MD5 hash of the header and of the entries that are in use.
    pub fn compute_hash(&self) -> [u8; Md5::HASH_SIZE] {
        let unused = size_of_val(&self.data.entries) - size_of_val(self.data.entries());
        let mut md5 = Md5::new();
        md5.update(bytes_of(&self.header));
        md5.update(&bytes_of(&self.data)[..size_of::<ProfileData>() - unused]);
        md5.finish()
    }
}

/// Names a revision of a profile.
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct ProfileMetadataEntry {
    pub profile: HashKey,
    pub revision: HashKey,
    pub unknown_0e: [u8; 0x32],
}

const _: () = assert!(size_of::<ProfileMetadataEntry>() == 0x40);

/// The list of all profiles, as it is in its file.
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct ProfileMetadata {
    pub num_entries: u32,
    pub unknown_04: u32,
    /// Changes with the list.
    pub revision_key: HashKey,
    pub unknown_0f: u8,
    pub unknown_10: [u8; 0x30],
    pub entries: [ProfileMetadataEntry; MAX_PROFILES],
}

const _: () = assert!(size_of::<ProfileMetadata>() == 0xCC0);

impl ProfileMetadata {
    /// Returns the entries that are in use.
    pub fn entries(&self) -> &[ProfileMetadataEntry] {
        &self.entries[..(self.num_entries as usize).min(MAX_PROFILES)]
    }

    /// Returns whether the list has this revision of a profile.
    #[doc(alias = "HasProfile")]
    pub fn contains(&self, profile: HashKey, revision: HashKey) -> bool {
        let mut entries = self.entries().iter();
        entries.any(|entry| entry.profile == profile && entry.revision == revision)
    }
}

impl fmt::Debug for ProfileMetadata {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProfileMetadata")
            .field("revision_key", &self.revision_key)
            .field("entries", &self.entries())
            .finish_non_exhaustive()
    }
}

/// Where to download a profile, with zeros after the text.
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(transparent)]
pub struct ProfileUrl(pub [u8; 0x100]);

#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct MetadataPayloadHeader {
    pub version: u32,
    pub unknown_04: [u8; 0x1C],
}

const _: () = assert!(size_of::<MetadataPayloadHeader>() == 0x20);

/// A list of profiles as the background agent sends it.
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct MetadataPayload {
    pub header: MetadataPayloadHeader,
    pub hash: [u8; Md5::HASH_SIZE],
    pub metadata: ProfileMetadata,
    /// The addresses of the profiles, in the order of the entries.
    pub profile_urls: [ProfileUrl; MAX_PROFILES],
    pub unknown_3ef0: [u8; 0x4110],
}

const _: () = assert!(size_of::<MetadataPayload>() == 0x8000);

impl MetadataPayload {
    /// Returns the MD5 hash of the header, the list and the addresses that are in use.
    pub fn compute_hash(&self) -> [u8; Md5::HASH_SIZE] {
        let mut md5 = Md5::new();
        md5.update(bytes_of(&self.header));
        md5.update(bytes_of(&self.metadata));
        for (url, _) in self.profile_urls.iter().zip(self.metadata.entries()) {
            md5.update(bytes_of(url));
        }
        md5.finish()
    }
}
