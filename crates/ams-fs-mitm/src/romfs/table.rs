// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The tables of directories and files in an image, read and written in large pieces.

use alloc::vec::Vec;

use ams_fs::{File, Storage, WriteOption};
use ams_results::{Error, Result, fs};
use bytemuck::{Pod, Zeroable};

use super::records::{Names, try_vec};
use crate::heap::BuildHeap;

/// Marks the end of a list of entries.
#[doc(alias = "EmptyEntry")]
pub const NONE: u32 = u32::MAX;

#[doc(alias = "MaxCachedSize")]
const MAX_WINDOW_SIZE: usize = 0x4_0000;
const MIN_WINDOW_SIZE: usize = 0x4000;
const MAX_ENTRY_SIZE: usize = size_of::<FileEntry>() + Names::MAX_LENGTH;

/// Allocates zeros for `size` bytes, or for less if there is little memory.
#[doc(alias = "DynamicTableCache")]
pub fn allocate_window(size: usize, heap: &BuildHeap) -> Result<Vec<u8, BuildHeap>> {
    let mut size = size.min(MAX_WINDOW_SIZE).next_power_of_two();
    loop {
        match try_vec(size, heap.clone()) {
            Ok(mut window) => {
                window.resize(size, 0);
                return Ok(window);
            }
            Err(error) if size / 2 < MIN_WINDOW_SIZE => return Err(error),
            Err(_) => size /= 2,
        }
    }
}

/// An entry without its name, which follows it.
pub trait Entry: Pod {
    fn name_size(&self) -> u32;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct DirectoryEntry {
    pub parent: u32,
    pub sibling: u32,
    pub child: u32,
    pub file: u32,
    pub hash: u32,
    pub name_size: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct FileEntry {
    pub parent: u32,
    pub sibling: u32,
    pub offset: i64,
    pub size: i64,
    pub hash: u32,
    pub name_size: u32,
}

const _: () = {
    assert!(size_of::<DirectoryEntry>() == 0x18);
    assert!(size_of::<FileEntry>() == 0x20);
};

impl Entry for DirectoryEntry {
    fn name_size(&self) -> u32 {
        self.name_size
    }
}

impl Entry for FileEntry {
    fn name_size(&self) -> u32 {
        self.name_size
    }
}

/// Returns the size of an entry with its name.
pub const fn entry_size<E>(name_size: usize) -> u64 {
    (size_of::<E>() + name_size.next_multiple_of(4)) as u64
}

/// Reads entries at any offset.
pub struct TableReader<'a> {
    storage: &'a dyn Storage,
    offset: i64,
    size: usize,
    window: Vec<u8, BuildHeap>,
    /// Which part of the table is in the window.
    loaded: Option<usize>,
    /// For entries that begin in one part and end in the next one.
    split: [u8; MAX_ENTRY_SIZE],
}

impl<'a> TableReader<'a> {
    pub fn new(storage: &'a dyn Storage, offset: i64, size: i64, heap: &BuildHeap) -> Result<Self> {
        let size = u32::try_from(size).map_err(|_| Error::from(fs::ROM_CORRUPTED))? as usize;
        Ok(Self {
            storage,
            offset,
            size,
            window: allocate_window(size, heap)?,
            loaded: None,
            split: [0; MAX_ENTRY_SIZE],
        })
    }

    /// Returns how many entries fit into the table.
    pub fn max_entries<E>(&self) -> usize {
        self.size / size_of::<E>()
    }

    fn load(&mut self, position: usize) -> Result {
        let part = position / self.window.len();
        if self.loaded != Some(part) {
            let start = part * self.window.len();
            let size = (self.size - start).min(self.window.len());
            self.loaded = None;
            self.storage
                .read(self.offset + start as i64, &mut self.window[..size])?;
            self.loaded = Some(part);
        }
        Ok(())
    }

    /// Returns `size` bytes, which can be in two parts of the table.
    fn bytes(&mut self, position: usize, size: usize) -> Result<&[u8]> {
        if size > MAX_ENTRY_SIZE || self.size.saturating_sub(position) < size {
            return Err(fs::ROM_CORRUPTED.into());
        }
        let start = position % self.window.len();
        if start + size <= self.window.len() {
            self.load(position)?;
            return Ok(&self.window[start..][..size]);
        }
        let split = &mut self.split[..size];
        self.storage.read(self.offset + position as i64, split)?;
        Ok(split)
    }

    /// Returns an entry without its name.
    pub fn entry_without_name<E: Entry>(&mut self, offset: u32) -> Result<E> {
        let bytes = self.bytes(offset as usize, size_of::<E>())?;
        Ok(bytemuck::pod_read_unaligned(bytes))
    }

    /// Returns an entry and its name.
    #[doc(alias = "GetEntry")]
    pub fn entry<E: Entry>(&mut self, offset: u32) -> Result<(E, &[u8])> {
        let position = offset as usize;
        let entry: E = self.entry_without_name(offset)?;
        let size = size_of::<E>().saturating_add(entry.name_size() as usize);
        let bytes = self.bytes(position, size)?;
        Ok((entry, &bytes[size_of::<E>()..]))
    }
}

/// Writes entries one after the other.
pub struct TableWriter<'a> {
    file: &'a dyn File,
    offset: i64,
    window: Vec<u8, BuildHeap>,
    used: usize,
}

impl<'a> TableWriter<'a> {
    pub fn new(file: &'a dyn File, offset: i64, size: u32, heap: &BuildHeap) -> Result<Self> {
        Ok(Self {
            file,
            offset,
            window: allocate_window(size as usize, heap)?,
            used: 0,
        })
    }

    pub fn write(&mut self, mut bytes: &[u8]) -> Result {
        while !bytes.is_empty() {
            let room = &mut self.window[self.used..];
            let size = room.len().min(bytes.len());
            room[..size].copy_from_slice(&bytes[..size]);
            bytes = &bytes[size..];
            self.used += size;
            if self.used == self.window.len() {
                self.flush()?;
            }
        }
        Ok(())
    }

    pub fn write_entry<E: Entry>(&mut self, entry: &E, name: &[u8]) -> Result {
        self.write(bytemuck::bytes_of(entry))?;
        self.write(name)?;
        self.write(&[0; 3][..name.len().next_multiple_of(4) - name.len()])
    }

    /// Writes what is still in memory.
    pub fn flush(&mut self) -> Result {
        let bytes = &self.window[..self.used];
        self.file.write(self.offset, bytes, WriteOption::empty())?;
        self.offset += self.used as i64;
        self.used = 0;
        Ok(())
    }
}
