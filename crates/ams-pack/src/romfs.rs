// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! RomFS images, laid out like `build_romfs` does it.

use std::collections::BTreeMap;
use std::path::Path;

use nx_format::romfs::{DirectoryEntry, FileEntry, Header, NONE};

use crate::fields::u32_of;
use crate::{Error, Result, read};

const DATA_OFFSET: u64 = 0x200;

/// The files and empty folders of an image. Paths have `/` between their parts
/// and no `/` at the start.
#[derive(Debug, Default)]
pub struct Tree {
    /// By path with a leading slash, which is the order of the tables.
    directories: BTreeMap<String, ()>,
    files: BTreeMap<String, Vec<u8>>,
}

impl Tree {
    pub fn add_directory(&mut self, path: &str) {
        let mut end = 0;
        for part in path.split('/').filter(|part| !part.is_empty()) {
            end += part.len() + 1;
            let full = format!("/{path}");
            self.directories.insert(full[..end].to_owned(), ());
        }
    }

    pub fn add_file(&mut self, path: &str, data: Vec<u8>) {
        if let Some((parent, _)) = path.rsplit_once('/') {
            self.add_directory(parent);
        }
        self.files.insert(format!("/{path}"), data);
    }

    pub fn from_directory(directory: &Path) -> Result<Self> {
        let mut tree = Self::default();
        tree.walk(directory, "")?;
        Ok(tree)
    }

    fn walk(&mut self, directory: &Path, prefix: &str) -> Result<()> {
        let error = |error| Error::new(format!("{}: {error}", directory.display()));
        for entry in std::fs::read_dir(directory).map_err(error)? {
            let path = entry.map_err(error)?.path();
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or_else(|| Error::new(format!("{}: not a UTF-8 name", path.display())))?;
            let name = format!("{prefix}{name}");
            if path.is_dir() {
                self.add_directory(&name);
                self.walk(&path, &format!("{name}/"))?;
            } else {
                self.add_file(&name, read(&path)?);
            }
        }
        Ok(())
    }

    pub fn build(&self) -> Result<Vec<u8>> {
        let paths: Vec<&str> = std::iter::once("")
            .chain(self.directories.keys().map(String::as_str))
            .collect();
        let files: Vec<(&str, &[u8])> = self
            .files
            .iter()
            .map(|(path, data)| (path.as_str(), data.as_slice()))
            .collect();
        let split = |path: &'_ str| {
            let (parent, name) = path.rsplit_once('/').unwrap_or(("", ""));
            let parent = paths.binary_search(&parent).expect("every parent is there");
            (parent, name.to_owned())
        };
        let directories: Vec<_> = paths.iter().map(|path| split(path)).collect();
        let file_names: Vec<_> = files.iter().map(|(path, _)| split(path)).collect();

        let directory_offsets = offsets(&directories, size_of::<DirectoryEntry>())?;
        let file_offsets = offsets(&file_names, size_of::<FileEntry>())?;

        // Children are linked in the order of the tables, so going backwards
        // gives every entry the sibling that follows it.
        let mut first_directory = vec![NONE; paths.len()];
        let mut first_file = vec![NONE; paths.len()];
        let mut directory_siblings = vec![NONE; paths.len()];
        let mut file_siblings = vec![NONE; files.len()];
        for (index, (parent, _)) in directories.iter().enumerate().skip(1).rev() {
            directory_siblings[index] = first_directory[*parent];
            first_directory[*parent] = directory_offsets.0[index];
        }
        for (index, (parent, _)) in file_names.iter().enumerate().rev() {
            file_siblings[index] = first_file[*parent];
            first_file[*parent] = file_offsets.0[index];
        }

        let mut image = vec![0; DATA_OFFSET as usize];
        let mut data_offsets = Vec::with_capacity(files.len());
        for (_, data) in &files {
            image.resize(image.len().next_multiple_of(0x10), 0);
            data_offsets.push(image.len() as u64 - DATA_OFFSET);
            image.extend_from_slice(data);
        }
        image.resize(image.len().next_multiple_of(4), 0);

        let mut directory_table = Table::new(paths.len(), directory_offsets.1);
        for (index, (parent, name)) in directories.iter().enumerate() {
            let parent = directory_offsets.0[*parent];
            let entry = DirectoryEntry {
                parent,
                sibling: directory_siblings[index],
                first_directory: first_directory[index],
                first_file: first_file[index],
                next_hash: directory_table.link(parent, name, directory_offsets.0[index]),
                name_size: u32_of(name.len())?,
            };
            directory_table.push(bytemuck::bytes_of(&entry), name);
        }
        let mut file_table = Table::new(files.len(), file_offsets.1);
        for (index, (parent, name)) in file_names.iter().enumerate() {
            let parent = directory_offsets.0[*parent];
            let entry = FileEntry {
                parent,
                sibling: file_siblings[index],
                data_offset: data_offsets[index],
                data_size: files[index].1.len() as u64,
                next_hash: file_table.link(parent, name, file_offsets.0[index]),
                name_size: u32_of(name.len())?,
            };
            file_table.push(bytemuck::bytes_of(&entry), name);
        }

        let mut append = |data: &[u8]| {
            let offset = image.len() as u64;
            image.extend_from_slice(data);
            (offset, data.len() as u64)
        };
        let directory_hashes = append(&directory_table.hash_bytes());
        let directory_entries = append(&directory_table.entries);
        let file_hashes = append(&file_table.hash_bytes());
        let file_entries = append(&file_table.entries);
        let header = Header {
            header_size: size_of::<Header>() as u64,
            directory_hash_table_offset: directory_hashes.0,
            directory_hash_table_size: directory_hashes.1,
            directory_table_offset: directory_entries.0,
            directory_table_size: directory_entries.1,
            file_hash_table_offset: file_hashes.0,
            file_hash_table_size: file_hashes.1,
            file_table_offset: file_entries.0,
            file_table_size: file_entries.1,
            file_data_offset: DATA_OFFSET,
        };
        image[..size_of::<Header>()].copy_from_slice(bytemuck::bytes_of(&header));
        Ok(image)
    }
}

/// The offset of every entry in its table, and the size of the table.
fn offsets(names: &[(usize, String)], fixed: usize) -> Result<(Vec<u32>, usize)> {
    let mut size = 0;
    let mut out = Vec::with_capacity(names.len());
    for (_, name) in names {
        out.push(u32_of(size)?);
        size += fixed + name.len().next_multiple_of(4);
    }
    Ok((out, size))
}

struct Table {
    buckets: Vec<u32>,
    entries: Vec<u8>,
}

impl Table {
    fn new(count: usize, size: usize) -> Self {
        let buckets = match count {
            0..3 => 3,
            3..19 => count | 1,
            _ => (count..)
                .find(|n| [2, 3, 5, 7, 11, 13, 17].iter().all(|d| n % d != 0))
                .expect("there are enough primes"),
        };
        Self {
            buckets: vec![NONE; buckets],
            entries: Vec::with_capacity(size),
        }
    }

    /// Puts an entry at the head of its hash chain and returns the old head.
    fn link(&mut self, parent: u32, name: &str, offset: u32) -> u32 {
        let hash = name.bytes().fold(parent ^ 123_456_789, |hash, byte| {
            hash.rotate_right(5) ^ u32::from(byte)
        });
        let bucket = hash as usize % self.buckets.len();
        std::mem::replace(&mut self.buckets[bucket], offset)
    }

    fn push(&mut self, entry: &[u8], name: &str) {
        self.entries.extend_from_slice(entry);
        self.entries.extend_from_slice(name.as_bytes());
        self.entries
            .resize(self.entries.len().next_multiple_of(4), 0);
    }

    fn hash_bytes(&self) -> Vec<u8> {
        self.buckets.iter().flat_map(|b| b.to_le_bytes()).collect()
    }
}
