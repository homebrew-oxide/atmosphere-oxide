// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! File systems that the services open from images and directories.

#[path = "../../ams-fssrv-adapters/tests/common/mod.rs"]
mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use ams_fs::rom::{HierarchicalRomFileTable, RomFileInfo, RomFileSystemInformation};
use ams_fs::*;
use ams_fssrv::{
    create_partition_file_system, create_rom_file_system, create_sub_directory_file_system,
};
use ams_results::{Result, fs};
use common::Tree;

/// Counts how often somebody reads.
struct CountingStorage {
    image: MemoryStorage<Vec<u8>>,
    reads: AtomicUsize,
}

impl Storage for CountingStorage {
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        self.reads.fetch_add(1, Ordering::Relaxed);
        self.image.read(offset, buffer)
    }

    fn write(&self, offset: i64, buffer: &[u8]) -> Result {
        self.image.write(offset, buffer)
    }

    fn flush(&self) -> Result {
        self.image.flush()
    }

    fn set_size(&self, size: i64) -> Result {
        self.image.set_size(size)
    }

    fn size(&self) -> Result<i64> {
        self.image.size()
    }

    fn operate_range(
        &self,
        output: &mut [u8],
        operation: OperationId,
        offset: i64,
        size: i64,
        input: &[u8],
    ) -> Result {
        self.image
            .operate_range(output, operation, offset, size, input)
    }
}

/// Builds a RomFS image with an empty file, whose tables have `size` bytes.
fn rom_fs(size: usize) -> Vec<u8> {
    const HEADER_SIZE: usize = size_of::<RomFileSystemInformation>();
    let sizes = [4, 0x40, 4, size - 0x48];
    let storages = sizes.map(|size| Arc::new(MemoryStorage::new(vec![0; size])));
    let [directory_buckets, directories, file_buckets, files] = storages.clone();
    HierarchicalRomFileTable::format(&directory_buckets, &file_buckets).unwrap();
    let mut table =
        HierarchicalRomFileTable::new(directory_buckets, directories, file_buckets, files).unwrap();
    table.create_root_directory().unwrap();
    let info = RomFileInfo { offset: 0, size: 0 };
    table.create_file(b"/file", info).unwrap();
    drop(table);

    let mut end = HEADER_SIZE;
    let offsets = sizes.map(|size| {
        end += size;
        (end - size) as i64
    });
    let information = RomFileSystemInformation {
        size: HEADER_SIZE as i64,
        directory_bucket_offset: offsets[0],
        directory_bucket_size: sizes[0] as i64,
        directory_entry_offset: offsets[1],
        directory_entry_size: sizes[1] as i64,
        file_bucket_offset: offsets[2],
        file_bucket_size: sizes[2] as i64,
        file_entry_offset: offsets[3],
        file_entry_size: sizes[3] as i64,
        body_offset: end as i64,
    };
    let mut image = bytemuck::bytes_of(&information).to_vec();
    for storage in storages {
        image.extend(Arc::into_inner(storage).unwrap().into_inner());
    }
    image
}

#[test]
fn small_rom_fs_tables_stay_in_memory() {
    for (size, is_cached) in [
        (0x100, true),
        (0x20000 - 4, true),
        (0x20000, false),
        (0x20004, false),
    ] {
        let storage = Arc::new(CountingStorage {
            image: MemoryStorage::new(rom_fs(size)),
            reads: AtomicUsize::new(0),
        });
        let file_system = create_rom_file_system(storage.clone()).unwrap();
        let reads = storage.reads.load(Ordering::Relaxed);
        let file = Path::from_static("/file");
        assert_eq!(file_system.entry_type(file), Ok(DirectoryEntryType::FILE));
        let has_read = storage.reads.load(Ordering::Relaxed) != reads;
        assert_eq!(has_read, !is_cached, "{size:#x}");
    }

    let damaged = Arc::new(MemoryStorage::new(vec![0xFF; 0x100]));
    assert!(create_rom_file_system(damaged).is_err());
}

#[test]
fn partitions_have_a_signature() {
    let mut image = b"PFS0\x01\0\0\0\x05\0\0\0\0\0\0\0".to_vec();
    image.extend([0; 8]);
    image.extend(3u64.to_le_bytes());
    image.extend([0; 8]);
    image.extend(b"file\0abc");
    let file_system =
        create_partition_file_system(Arc::new(MemoryStorage::new(image.clone()))).unwrap();
    let file = file_system
        .open_file(Path::from_static("/file"), OpenMode::READ)
        .unwrap();
    let mut bytes = [0; 4];
    assert_eq!(file.read(0, &mut bytes, ReadOption::empty()), Ok(3));
    assert_eq!(&bytes, b"abc\0");

    image[0] = b'H';
    let result = create_partition_file_system(Arc::new(MemoryStorage::new(image)));
    let error = result.err().unwrap();
    assert_eq!(error, fs::PARTITION_SIGNATURE_VERIFICATION_FAILED);
}

#[test]
fn sub_directories_must_exist() {
    let tree = Arc::new(Tree::new());
    let directory = Path::from_static("/directory");
    let option = CreateOption::empty();
    tree.create_directory(directory).unwrap();
    tree.create_file(Path::from_static("/directory/file"), 0, option)
        .unwrap();

    let file_system = create_sub_directory_file_system(tree.clone(), directory).unwrap();
    let file = Path::from_static("/file");
    assert_eq!(file_system.entry_type(file), Ok(DirectoryEntryType::FILE));
    for missing in ["/other", "/directory/file"] {
        let result = create_sub_directory_file_system(tree.clone(), Path::from_static(missing));
        assert_eq!(result.err().unwrap(), fs::PATH_NOT_FOUND);
    }
}
