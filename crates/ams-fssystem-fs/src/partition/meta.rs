// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::vec::Vec;

use ams_crypto::Digest;
use ams_fs::{Storage, try_buffer};
use ams_results::{Error, Result, fs};
use bytemuck::{AnyBitPattern, Pod, Zeroable};

use super::Sha256;

/// The kind of a partition image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PartitionFormat {
    /// `PFS0`, for example in packages for installation.
    #[doc(alias = "PartitionFileSystemFormat")]
    Plain,
    /// `HFS0`, which has hashes of the files and is used by game cards.
    #[doc(alias = "Sha256PartitionFileSystemFormat")]
    Sha256,
}

impl PartitionFormat {
    /// Files begin at a multiple of this after the metadata.
    #[doc(alias = "FileDataAlignmentSize")]
    pub const fn file_alignment(self) -> usize {
        match self {
            Self::Plain => 0x20,
            Self::Sha256 => 0x200,
        }
    }

    #[doc(alias = "VersionSignature")]
    const fn signature(self) -> [u8; 4] {
        match self {
            Self::Plain => *b"PFS0",
            Self::Sha256 => *b"HFS0",
        }
    }

    const fn signature_error(self) -> Error {
        match self {
            Self::Plain => fs::PARTITION_SIGNATURE_VERIFICATION_FAILED,
            Self::Sha256 => fs::SHA256_PARTITION_SIGNATURE_VERIFICATION_FAILED,
        }
    }

    const fn entry_size(self) -> usize {
        match self {
            Self::Plain => size_of::<RawEntry>(),
            Self::Sha256 => size_of::<RawEntry>() + size_of::<RawHashTarget>(),
        }
    }
}

#[doc(alias = "PartitionFileSystemHeader")]
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Header {
    signature: [u8; 4],
    entry_count: i32,
    name_table_size: u32,
    reserved: u32,
}

const _: () = assert!(size_of::<Header>() == 0x10);

impl Header {
    /// Returns where the names begin and where the metadata ends.
    fn layout(&self, format: PartitionFormat) -> Result<(usize, usize)> {
        if self.signature != format.signature() {
            return Err(format.signature_error());
        }
        // Upstream has no check here. The size wraps around then, and nearly always it is more than
        // any heap has.
        let entry_count = usize::try_from(self.entry_count)
            .map_err(|_| fs::ALLOCATION_MEMORY_FAILED_IN_PARTITION_FILE_SYSTEM_META_A)?;
        let names = size_of::<Self>() + entry_count * format.entry_size();
        Ok((names, names + self.name_table_size as usize))
    }
}

/// What the entries of both formats begin with.
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct RawEntry {
    offset: u64,
    size: u64,
    name_offset: u32,
    /// Reserved in `PFS0`.
    hash_target_size: u32,
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct RawHashTarget {
    offset: u64,
    hash: [u8; 0x20],
}

const _: () = assert!(size_of::<RawEntry>() == 0x18 && size_of::<RawHashTarget>() == 0x28);

/// A file in a partition image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PartitionEntry {
    /// Counts from the end of the metadata.
    pub offset: u64,
    pub size: u64,
    /// Counts from the start of the names.
    pub name_offset: u32,
    /// Only files in [`PartitionFormat::Sha256`] have it.
    pub hash_target: Option<HashTarget>,
}

/// The part of a file that has a hash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HashTarget {
    /// Counts from the start of the file.
    pub offset: u64,
    pub size: u32,
    pub hash: [u8; 0x20],
}

/// The names and places of the files in a partition image.
#[doc(alias("PartitionFileSystemMetaCore", "Sha256PartitionFileSystemMeta"))]
#[derive(Debug)]
pub struct PartitionFileSystemMeta {
    format: PartitionFormat,
    bytes: Vec<u8>,
    entry_count: usize,
    /// Where the names begin in `bytes`. They go until the end.
    names: usize,
}

impl PartitionFileSystemMeta {
    /// Reads the metadata from the start of an image.
    #[doc(alias = "Initialize")]
    pub fn read<S: Storage + ?Sized>(storage: &S, format: PartitionFormat) -> Result<Self> {
        let bytes = Self::read_bytes(
            storage,
            format,
            fs::ALLOCATION_MEMORY_FAILED_IN_PARTITION_FILE_SYSTEM_META_A,
        )?;
        Self::parse(bytes, format, fs::INVALID_SIZE)
    }

    /// Like [`read`](Self::read) for [`PartitionFormat::Sha256`], and checks the hash of the
    /// metadata.
    ///
    /// Some hashes on game cards include one more byte after the metadata, the `suffix`.
    #[doc(alias = "Initialize")]
    pub fn read_with_hash<S: Storage + ?Sized>(
        storage: &S,
        hash: &[u8; 0x20],
        suffix: Option<u8>,
    ) -> Result<Self> {
        let bytes = Self::read_bytes(
            storage,
            PartitionFormat::Sha256,
            fs::ALLOCATION_MEMORY_FAILED_IN_PARTITION_FILE_SYSTEM_META_B,
        )?;

        let mut hasher = Sha256::new();
        hasher.update(&bytes);
        hasher.update(suffix.as_slice());
        if hasher.finish() != *hash {
            return Err(fs::SHA256_PARTITION_HASH_VERIFICATION_FAILED);
        }

        Self::parse(
            bytes,
            PartitionFormat::Sha256,
            fs::INVALID_SHA256_PARTITION_META_DATA_SIZE,
        )
    }

    fn read_bytes<S: Storage + ?Sized>(
        storage: &S,
        format: PartitionFormat,
        out_of_memory: Error,
    ) -> Result<Vec<u8>> {
        let mut bytes = try_buffer(Self::query_size(storage, format)?, out_of_memory)?;
        storage.read(0, &mut bytes)?;
        Ok(bytes)
    }

    fn parse(bytes: Vec<u8>, format: PartitionFormat, wrong_size: Error) -> Result<Self> {
        let header: Header = read_at(&bytes, 0);
        let (names, size) = header.layout(format)?;
        // The storage can have changed since its size was read.
        if size != bytes.len() {
            return Err(wrong_size);
        }
        Ok(Self {
            format,
            bytes,
            entry_count: header.entry_count as usize,
            names,
        })
    }

    /// Reads the size of the metadata.
    #[doc(alias = "QueryMetaDataSize")]
    pub fn query_size<S: Storage + ?Sized>(storage: &S, format: PartitionFormat) -> Result<usize> {
        let mut header = Header::zeroed();
        storage.read(0, bytemuck::bytes_of_mut(&mut header))?;
        let (_, size) = header.layout(format)?;
        Ok(size)
    }

    /// Returns the size of the metadata, which is where the files begin.
    #[doc(alias = "GetMetaDataSize")]
    pub fn size(&self) -> usize {
        self.bytes.len()
    }

    #[doc(alias = "GetEntryCount")]
    pub fn entry_count(&self) -> usize {
        self.entry_count
    }

    #[doc(alias = "GetEntry")]
    pub fn entry(&self, index: usize) -> Option<PartitionEntry> {
        if index >= self.entry_count {
            return None;
        }
        let start = size_of::<Header>() + index * self.format.entry_size();
        let entry: RawEntry = read_at(&self.bytes, start);
        let hash_target = match self.format {
            PartitionFormat::Plain => None,
            PartitionFormat::Sha256 => {
                let target: RawHashTarget = read_at(&self.bytes, start + size_of::<RawEntry>());
                Some(HashTarget {
                    offset: target.offset,
                    size: entry.hash_target_size,
                    hash: target.hash,
                })
            }
        };
        Some(PartitionEntry {
            offset: entry.offset,
            size: entry.size,
            name_offset: entry.name_offset,
            hash_target,
        })
    }

    /// Returns the name of an entry, unless it begins outside of the names.
    #[doc(alias = "GetEntryName")]
    pub fn entry_name(&self, index: usize) -> Option<&[u8]> {
        self.name_at(self.entry(index)?).map(|(name, _)| name)
    }

    /// Finds an entry by its name.
    #[doc(alias = "GetEntryIndex")]
    pub fn entry_index(&self, name: &[u8]) -> Option<usize> {
        for index in 0..self.entry_count {
            // Upstream finds the first entry when there is an invalid one before the right one.
            let Some((entry_name, is_complete)) = self.name_at(self.entry(index)?) else {
                return Some(0);
            };
            // The last name can end with the metadata. Then it is enough that `name` begins with
            // it.
            if name == entry_name || !is_complete && name.starts_with(entry_name) {
                return Some(index);
            }
        }
        None
    }

    /// Returns the name of an entry, and whether there is a zero after it.
    fn name_at(&self, entry: PartitionEntry) -> Option<(&[u8], bool)> {
        let names = &self.bytes[self.names..];
        let name = names.get(entry.name_offset as usize..)?;
        if name.is_empty() {
            return None;
        }
        Some(match name.iter().position(|&byte| byte == 0) {
            Some(length) => (&name[..length], true),
            None => (name, false),
        })
    }
}

fn read_at<T: AnyBitPattern>(bytes: &[u8], offset: usize) -> T {
    bytemuck::pod_read_unaligned(&bytes[offset..offset + size_of::<T>()])
}
