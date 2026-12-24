// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Random trees of files, and RomFS images of them.

#![allow(dead_code, reason = "not every test uses everything")]

pub mod faulty;

use std::collections::BTreeMap;

use ams_fs::rom::{HierarchicalRomFileTable, RomFileInfo, RomFileSystemInformation};
use ams_fs::{FileSystem, MemoryStorage, PathBuf};
use ams_fs_mitm::romfs::LooseFiles;
use ams_fs_mock::MockFileSystem;

type Table<'a> = HierarchicalRomFileTable<&'a MemoryStorage<Vec<u8>>>;

pub const BODY_OFFSET: usize = 0x200;

pub struct Random(u64);

impl Random {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        value ^ (value >> 31)
    }

    pub fn below(&mut self, end: usize) -> usize {
        (self.next() % end as u64) as usize
    }

    /// Bytes that are hard to mix up with those of another file.
    pub fn bytes(&mut self, size: usize) -> Vec<u8> {
        let words = (0..size.div_ceil(8)).flat_map(|_| self.next().to_le_bytes());
        let mut bytes: Vec<u8> = words.collect();
        bytes.truncate(size);
        bytes
    }
}

/// The contents of files by path, or nothing for a directory.
pub type Tree = BTreeMap<String, Option<Vec<u8>>>;

/// Names that sort differently with and without a slash after them, and others.
const NAMES: [&str; 14] = [
    "a", "a-b", "a.b", "a b", "A", "a0", "aa", "ab", "b", "data", "data.bin", "é", "日本", "z~",
];

fn random_name(random: &mut Random) -> String {
    match random.below(4) {
        0 => {
            let length = 1 + random.below(40);
            let letters = (0..length).map(|_| char::from(b'a' + random.below(26) as u8));
            letters.collect()
        }
        1 => format!("{}{}", NAMES[random.below(NAMES.len())], random.below(20)),
        _ => NAMES[random.below(NAMES.len())].into(),
    }
}

pub fn random_tree(random: &mut Random, entries: usize) -> Tree {
    let mut tree = Tree::new();
    let mut directories = vec![String::new()];
    for _ in 0..entries {
        let parent = &directories[random.below(directories.len())];
        let path = format!("{parent}/{}", random_name(random));
        if tree.contains_key(&path) || path.len() > 0x200 {
            continue;
        }
        let contents = match random.below(8) {
            0 | 1 => {
                directories.push(path.clone());
                None
            }
            2 => Some(Vec::new()),
            3 => {
                let size = random.below(0x1800);
                Some(random.bytes(size))
            }
            _ => {
                let size = random.below(0x50);
                Some(random.bytes(size))
            }
        };
        tree.insert(path, contents);
    }
    tree
}

/// Adds the directories above every path.
fn with_directories(tree: &Tree) -> Tree {
    let mut all = tree.clone();
    for path in tree.keys() {
        for (index, _) in path.match_indices('/').skip(1) {
            all.entry(path[..index].into()).or_insert(None);
        }
    }
    all
}

/// Makes an image with the entries of the tables in a random order.
pub fn image_of(tree: &Tree, random: &mut Random) -> Vec<u8> {
    let tree = with_directories(tree);
    let mut body = Vec::new();
    let mut entries = Vec::new();
    let mut directory_size = Table::directory_entry_size(0);
    let mut file_size = 0;
    let mut files = 0;
    for (path, contents) in &tree {
        let name_size = (path.len() - path.rfind('/').unwrap() - 1) as u32;
        let info = contents.as_ref().map(|contents| {
            body.resize(body.len().next_multiple_of(0x10), 0);
            // Upstream keeps such gaps.
            if random.below(20) == 0 {
                body.resize(body.len() + 0x10 * random.below(5), 0xEE);
            }
            let info = RomFileInfo {
                offset: body.len() as i64,
                size: contents.len() as i64,
            };
            body.extend_from_slice(contents);
            file_size += Table::file_entry_size(name_size);
            files += 1;
            info
        });
        if info.is_none() {
            directory_size += Table::directory_entry_size(name_size);
        }
        // Parents must come first.
        let depth = path.matches('/').count();
        entries.push((info.is_some(), depth, random.next(), path, info));
    }
    entries.sort_by_key(|(is_file, depth, order, ..)| (*is_file, *depth, *order));

    let directories = 1 + (tree.len() - files) as u32;
    let storages = [
        Table::directory_bucket_storage_size(directories),
        directory_size,
        Table::file_bucket_storage_size(files as u32),
        file_size,
    ]
    .map(|size| MemoryStorage::new(vec![0; size as usize]));
    let [
        directory_buckets,
        directory_entries,
        file_buckets,
        file_entries,
    ] = &storages;
    Table::format(&directory_buckets, &file_buckets).unwrap();
    let mut table = Table::new(
        directory_buckets,
        directory_entries,
        file_buckets,
        file_entries,
    )
    .unwrap();
    table.create_root_directory().unwrap();
    for (_, _, _, path, info) in entries {
        match info {
            Some(info) => drop(table.create_file(path.as_bytes(), info).unwrap()),
            None => drop(table.create_directory(path.as_bytes()).unwrap()),
        }
    }

    let mut image = vec![0; BODY_OFFSET];
    image.extend_from_slice(&body);
    image.resize(image.len().next_multiple_of(4), 0);
    let mut parts = storages.map(|storage| {
        let bytes = storage.into_inner();
        let start = image.len() as i64;
        image.extend_from_slice(&bytes);
        (start, bytes.len() as i64)
    });
    let mut part = parts.iter_mut().map(|part| *part);
    let mut next = || part.next().unwrap();
    let (directory_bucket_offset, directory_bucket_size) = next();
    let (directory_entry_offset, directory_entry_size) = next();
    let (file_bucket_offset, file_bucket_size) = next();
    let (file_entry_offset, file_entry_size) = next();
    let header = RomFileSystemInformation {
        size: size_of::<RomFileSystemInformation>() as i64,
        directory_bucket_offset,
        directory_bucket_size,
        directory_entry_offset,
        directory_entry_size,
        file_bucket_offset,
        file_bucket_size,
        file_entry_offset,
        file_entry_size,
        body_offset: BODY_OFFSET as i64,
    };
    image[..0x50].copy_from_slice(bytemuck::bytes_of(&header));
    image
}

pub fn sd_card_with(tree: &Tree) -> MockFileSystem {
    let sd_card = MockFileSystem::new();
    for (path, contents) in tree {
        match contents {
            Some(contents) => drop(sd_card.add(&format!("/romfs{path}"), contents.clone())),
            None => {
                // The mock only makes directories for files.
                let marker = format!("/romfs{path}/x");
                sd_card.add(&marker, "");
                let marker = PathBuf::fixed(format_args!("{marker}")).unwrap();
                sd_card.delete_file(marker.as_path()).unwrap();
            }
        }
    }
    sd_card
}

pub fn loose_files(sd_card: impl FileSystem + 'static) -> LooseFiles {
    LooseFiles {
        file_system: std::sync::Arc::new(sd_card),
        root: PathBuf::fixed(format_args!("/romfs")).unwrap(),
    }
}
