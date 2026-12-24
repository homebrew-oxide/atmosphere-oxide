// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The format of the file of a [`MemoryKeyValueStore`](crate::MemoryKeyValueStore).

use alloc::vec::Vec;

use ams_results::{Result, kvdb};
use bytemuck::{Pod, Zeroable};

const HEADER_MAGIC: [u8; 4] = *b"IMKV";
const ENTRY_MAGIC: [u8; 4] = *b"IMEN";

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct ArchiveHeader {
    magic: [u8; 4],
    padding: u32,
    entry_count: u32,
}

const _: () = assert!(size_of::<ArchiveHeader>() == 0xC);

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct ArchiveEntryHeader {
    magic: [u8; 4],
    key_size: u32,
    value_size: u32,
}

const _: () = assert!(size_of::<ArchiveEntryHeader>() == 0xC);

/// Reads the entries of an archive, which can have any bytes.
#[derive(Clone, Debug)]
pub struct ArchiveReader<'a> {
    rest: &'a [u8],
    entry_count: usize,
}

impl<'a> ArchiveReader<'a> {
    pub fn new(archive: &'a [u8]) -> Result<Self> {
        let mut reader = Self {
            rest: archive,
            entry_count: 0,
        };
        let header: ArchiveHeader = reader.read_header()?;
        if header.magic != HEADER_MAGIC {
            return Err(kvdb::INVALID_KEY_VALUE);
        }
        reader.entry_count = header.entry_count as usize;
        Ok(reader)
    }

    /// Returns the number of entries that the archive should have.
    #[doc(alias = "ReadEntryCount")]
    pub const fn entry_count(&self) -> usize {
        self.entry_count
    }

    /// Returns the next key and its value.
    ///
    /// There is no end of the entries, so this must not be called more than
    /// [`entry_count`](Self::entry_count) times.
    #[doc(alias = "GetEntrySize")]
    pub fn read_entry(&mut self) -> Result<(&'a [u8], &'a [u8])> {
        let header: ArchiveEntryHeader = self.read_header()?;
        if header.magic != ENTRY_MAGIC {
            return Err(kvdb::INVALID_KEY_VALUE);
        }
        let key = self.read(header.key_size as usize)?;
        // The original has no memory for a value that is larger than the archive.
        let value = self
            .read(header.value_size as usize)
            .map_err(|_| kvdb::ALLOCATION_FAILED)?;
        Ok((key, value))
    }

    fn read(&mut self, size: usize) -> Result<&'a [u8]> {
        // Nothing in an archive is empty.
        let (bytes, rest) = self
            .rest
            .split_at_checked(size)
            .filter(|(bytes, _)| !bytes.is_empty())
            .ok_or(kvdb::INVALID_KEY_VALUE)?;
        self.rest = rest;
        Ok(bytes)
    }

    fn read_header<T: Pod>(&mut self) -> Result<T> {
        self.read(size_of::<T>()).map(bytemuck::pod_read_unaligned)
    }
}

/// Makes an archive from keys and values, which must not be empty.
#[doc(alias("ArchiveWriter", "ArchiveSizeHelper"))]
pub fn write_archive<'a>(
    entries: impl ExactSizeIterator<Item = (&'a [u8], &'a [u8])> + Clone,
) -> Result<Vec<u8>> {
    let sizes = entries.clone().map(|(key, value)| key.len() + value.len());
    let size = size_of::<ArchiveHeader>()
        + entries.len() * size_of::<ArchiveEntryHeader>()
        + sizes.sum::<usize>();
    let to_u32 = |value| u32::try_from(value).map_err(|_| kvdb::INVALID_KEY_VALUE);

    let mut archive = Vec::new();
    archive
        .try_reserve_exact(size)
        .map_err(|_| kvdb::ALLOCATION_FAILED)?;
    archive.extend_from_slice(bytemuck::bytes_of(&ArchiveHeader {
        magic: HEADER_MAGIC,
        padding: 0,
        entry_count: to_u32(entries.len())?,
    }));
    for (key, value) in entries {
        if key.is_empty() || value.is_empty() {
            return Err(kvdb::INVALID_KEY_VALUE);
        }
        archive.extend_from_slice(bytemuck::bytes_of(&ArchiveEntryHeader {
            magic: ENTRY_MAGIC,
            key_size: to_u32(key.len())?,
            value_size: to_u32(value.len())?,
        }));
        archive.extend_from_slice(key);
        archive.extend_from_slice(value);
    }
    Ok(archive)
}
