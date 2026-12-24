// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Builds RomFS images.

use ams_fs::MemoryStorage;
use ams_fs::rom::{HierarchicalRomFileTable, RomFileInfo, RomFileSystemInformation};

/// Returns an image with the directories and files. The bytes of the last file end the image.
pub fn rom_fs_image(directories: &[&str], files: &[(&str, &[u8])]) -> Vec<u8> {
    let storages = [0x40, 0x400, 0x40, 0x400].map(|size| MemoryStorage::new(vec![0; size]));
    let [
        directory_buckets,
        directory_entries,
        file_buckets,
        file_entries,
    ] = &storages;
    HierarchicalRomFileTable::format(&directory_buckets, &file_buckets).unwrap();
    let mut table = HierarchicalRomFileTable::new(
        directory_buckets,
        directory_entries,
        file_buckets,
        file_entries,
    )
    .unwrap();
    table.create_root_directory().unwrap();
    for directory in directories {
        table.create_directory(directory.as_bytes()).unwrap();
    }
    let mut body = Vec::new();
    for (path, bytes) in files {
        let info = RomFileInfo {
            offset: body.len() as i64,
            size: bytes.len() as i64,
        };
        table.create_file(path.as_bytes(), info).unwrap();
        body.extend_from_slice(bytes);
    }
    let (directory_entry_size, file_entry_size) = table.total_entry_sizes();

    let information = RomFileSystemInformation {
        size: 0x50,
        directory_bucket_offset: 0x50,
        directory_bucket_size: 0x40,
        directory_entry_offset: 0x90,
        directory_entry_size,
        file_bucket_offset: 0x490,
        file_bucket_size: 0x40,
        file_entry_offset: 0x4D0,
        file_entry_size,
        body_offset: 0x8D0,
    };
    let mut image = bytemuck::bytes_of(&information).to_vec();
    for storage in storages {
        image.extend(storage.into_inner());
    }
    image.extend(body);
    image
}
