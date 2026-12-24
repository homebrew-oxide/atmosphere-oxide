// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! RomFS images that are built here, whole and damaged.

mod common;

use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use ams_fs::rom::{HierarchicalRomFileTable, RomFileInfo, RomFileSystemInformation};
use ams_fs::*;
use ams_fssystem_fs::RomFsFileSystem;
use ams_results::{Result, fs};
use common::{contents, path};

const BODY_OFFSET: usize = 0x200;

fn build() -> Vec<u8> {
    let sizes = [0xC, 0x100, 0x10, 0x200];
    let storages = sizes.map(|size| Arc::new(MemoryStorage::new(vec![0; size])));
    let [directory_buckets, directories, file_buckets, files] = storages.clone();
    HierarchicalRomFileTable::format(&directory_buckets, &file_buckets).unwrap();
    let mut table =
        HierarchicalRomFileTable::new(directory_buckets, directories, file_buckets, files).unwrap();

    let mut body = Vec::new();
    table.create_root_directory().unwrap();
    for directory in ["/a", "/a/b", "/a/b/c", "/z"] {
        table.create_directory(directory.as_bytes()).unwrap();
    }
    for (name, size) in [
        ("/file", 5),
        ("/a/empty", 0),
        ("/a/b/c/deep", 0x123),
        ("/a/x", 1),
    ] {
        let info = RomFileInfo {
            offset: body.len() as i64,
            size,
        };
        table.create_file(name.as_bytes(), info).unwrap();
        body.extend((0..size as usize).map(|i| (i + name.len()) as u8));
    }
    drop(table);

    let mut offset = BODY_OFFSET + body.len();
    let offsets = sizes.map(|size| {
        offset += size;
        (offset - size) as i64
    });
    let information = RomFileSystemInformation {
        size: 0x50,
        directory_bucket_offset: offsets[0],
        directory_bucket_size: sizes[0] as i64,
        directory_entry_offset: offsets[1],
        directory_entry_size: sizes[1] as i64,
        file_bucket_offset: offsets[2],
        file_bucket_size: sizes[2] as i64,
        file_entry_offset: offsets[3],
        file_entry_size: sizes[3] as i64,
        body_offset: BODY_OFFSET as i64,
    };
    let mut image = bytemuck::bytes_of(&information).to_vec();
    image.resize(BODY_OFFSET, 0);
    image.extend(body);
    for storage in storages {
        image.extend(Arc::into_inner(storage).unwrap().into_inner());
    }
    image
}

fn open(image: Vec<u8>) -> [Result<RomFsFileSystem>; 2] {
    let storage = Arc::new(MemoryStorage::new(image));
    [
        RomFsFileSystem::new(storage.clone()),
        RomFsFileSystem::with_cached_tables(storage),
    ]
}

#[test]
fn files_are_found_and_read() {
    let bytes = |start: usize, size: usize| Some((start..start + size).map(|i| i as u8).collect());
    let expected = [
        ("a".into(), None),
        ("a/b".into(), None),
        ("a/b/c".into(), None),
        ("a/b/c/deep".into(), bytes(11, 0x123)),
        ("a/empty".into(), bytes(8, 0)),
        ("a/x".into(), bytes(4, 1)),
        ("file".into(), bytes(5, 5)),
        ("z".into(), None),
    ];
    let image = build();
    let size = RomFsFileSystem::required_memory_size(&MemoryStorage::new(image.clone())).unwrap();
    assert_eq!(size, 0xC + 0x100 + 0x10 + 0x200);

    for file_system in open(image) {
        let file_system = file_system.unwrap();
        assert_eq!(contents(&file_system, Path::ROOT).unwrap(), expected);
        assert_eq!(
            file_system.file_base_offset(path("/a/x")),
            Ok(0x200 + 5 + 0x123)
        );
        for (name, entry_type) in [
            ("/", Ok(DirectoryEntryType::DIRECTORY)),
            ("/a/b", Ok(DirectoryEntryType::DIRECTORY)),
            ("/a/x", Ok(DirectoryEntryType::FILE)),
            ("/a/y", Err(fs::PATH_NOT_FOUND)),
            ("/a/y/z", Err(fs::PATH_NOT_FOUND)),
        ] {
            assert_eq!(file_system.entry_type(path(name)), entry_type);
        }
        assert_eq!(
            file_system.entry_type(Path::EMPTY),
            Err(fs::INVALID_PATH_FORMAT)
        );
        assert_eq!(file_system.free_space_size(Path::ROOT), Ok(0));
        assert_eq!(
            file_system.total_space_size(Path::ROOT),
            Err(fs::NOT_IMPLEMENTED)
        );

        let open = |name, mode| file_system.open_file(path(name), mode).err();
        assert_eq!(open("/a/y", OpenMode::READ), Some(fs::PATH_NOT_FOUND));
        assert_eq!(open("/a", OpenMode::READ), Some(fs::DBM_INVALID_OPERATION));
        assert_eq!(
            open("/a/x", OpenMode::READ_WRITE),
            Some(fs::INVALID_OPEN_MODE)
        );
        let directory = file_system.open_directory(path("/a/x"), OpenDirectoryMode::ALL);
        assert_eq!(directory.err(), Some(fs::DBM_INVALID_OPERATION));
        let directory = file_system.open_directory(path("/x"), OpenDirectoryMode::ALL);
        assert_eq!(directory.err(), Some(fs::PATH_NOT_FOUND));
    }
}

#[test]
fn directories_are_read_in_pieces() {
    let [file_system, _] = open(build());
    let file_system = file_system.unwrap();
    for (mode, expected) in [
        (OpenDirectoryMode::ALL, &["b", "empty", "x"][..]),
        (OpenDirectoryMode::DIRECTORY, &["b"]),
        (OpenDirectoryMode::FILE, &["empty", "x"]),
    ] {
        for size in 1..5 {
            let directory = file_system.open_directory(path("/a"), mode).unwrap();
            assert_eq!(directory.entry_count(), Ok(expected.len() as i64));
            let mut entries = vec![DirectoryEntry::default(); size];
            let mut names = Vec::new();
            loop {
                let count = directory.read(&mut entries).unwrap();
                if count == 0 {
                    break;
                }
                assert_eq!(count, size.min(expected.len() - names.len()));
                names.extend(entries[..count].iter().map(|entry| entry.name().to_vec()));
            }
            assert!(names.iter().eq(expected.iter().map(|name| name.as_bytes())));
            assert_eq!(directory.entry_count(), Ok(expected.len() as i64));
        }
    }
}

/// Has no buffers from time to time, and remembers the operations. No operation of a file system needs
/// so many reads that it always fails.
struct Busy {
    storage: MemoryStorage<Vec<u8>>,
    read_count: AtomicUsize,
    operations: Mutex<Vec<(OperationId, i64, i64)>>,
}

impl Storage for Busy {
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        if self.read_count.fetch_add(1, Relaxed) % 41 == 40 {
            return Err(fs::BUFFER_ALLOCATION_FAILED);
        }
        self.storage.read(offset, buffer)
    }

    fn write(&self, _offset: i64, _buffer: &[u8]) -> Result {
        unreachable!()
    }

    fn flush(&self) -> Result {
        unreachable!()
    }

    fn set_size(&self, _size: i64) -> Result {
        unreachable!()
    }

    fn size(&self) -> Result<i64> {
        self.storage.size()
    }

    fn operate_range(
        &self,
        _output: &mut [u8],
        operation: OperationId,
        offset: i64,
        size: i64,
        _input: &[u8],
    ) -> Result {
        self.operations
            .lock()
            .unwrap()
            .push((operation, offset, size));
        Ok(())
    }
}

#[test]
fn accesses_wait_for_buffers() {
    let storage = Arc::new(Busy {
        storage: MemoryStorage::new(build()),
        read_count: AtomicUsize::new(0),
        operations: Mutex::default(),
    });
    let file_system = RomFsFileSystem::new(storage.clone()).unwrap();
    let [expected, _] = open(build());
    let expected = contents(&expected.unwrap(), Path::ROOT);
    assert_eq!(contents(&file_system, Path::ROOT), expected);
    assert!(storage.read_count.load(Relaxed) > 50);

    let file = file_system
        .open_file(path("/file"), OpenMode::READ)
        .unwrap();
    file.invalidate(1, 2).unwrap();
    file.query_range(1, 2).unwrap();
    file.query_range(1, 5).unwrap();
    file.query_range(1, i64::MAX).unwrap();
    assert_eq!(file.query_range(-1, 1), Err(fs::INVALID_OFFSET));
    assert_eq!(file.query_range(6, 1), Err(fs::OUT_OF_RANGE));
    let expected = [
        (OperationId::INVALIDATE, 0, i64::MAX),
        (OperationId::QUERY_RANGE, 0x201, 2),
        (OperationId::QUERY_RANGE, 0x201, 4),
        (OperationId::QUERY_RANGE, 0x201, 4),
    ];
    assert_eq!(*storage.operations.lock().unwrap(), expected);
}

#[test]
fn nothing_can_be_written() {
    let [file_system, _] = open(build());
    let file_system = file_system.unwrap();
    let file = file_system
        .open_file(path("/file"), OpenMode::READ)
        .unwrap();
    let write = file.write(0, b"a", WriteOption::empty());
    assert_eq!(write, Err(fs::WRITE_NOT_PERMITTED));
    assert_eq!(file.set_size(1), Err(fs::WRITE_NOT_PERMITTED));
    file.flush().unwrap();
    let fill = file.operate_range(&mut [], OperationId::FILL_ZERO, 0, 1, &[]);
    assert_eq!(fill, Err(fs::UNSUPPORTED_OPERATE_RANGE_FOR_ROM_FS_FILE));

    let unsupported = Err(fs::UNSUPPORTED_WRITE_FOR_ROM_FS_FILE_SYSTEM);
    let name = path("/a");
    assert_eq!(
        file_system.create_file(name, 0, CreateOption::empty()),
        unsupported
    );
    assert_eq!(file_system.delete_file(name), unsupported);
    assert_eq!(file_system.create_directory(name), unsupported);
    assert_eq!(file_system.delete_directory(name), unsupported);
    assert_eq!(file_system.delete_directory_recursively(name), unsupported);
    assert_eq!(file_system.clean_directory_recursively(name), unsupported);
    assert_eq!(file_system.rename_file(name, name), unsupported);
    assert_eq!(file_system.rename_directory(name, name), unsupported);
    assert_eq!(
        file_system.commit_provisionally(0),
        Err(fs::UNSUPPORTED_COMMIT_PROVISIONALLY_FOR_ROM_FS_FILE_SYSTEM)
    );
    file_system.commit().unwrap();
}

#[test]
fn random_damage_never_panics() {
    let image = build();
    let tables = image.len() - (0xC + 0x100 + 0x10 + 0x200);
    let mut state = 1u64;
    let mut random = |end: usize| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (state >> 33) as usize % end
    };
    for _ in 0..5000 {
        let mut image = image.clone();
        for _ in 0..=random(4) {
            // The sizes in the header stay small, as the memory for a cache has no limit here.
            let index = match random(8) {
                0 => random(10) * 8 + [0, 1, 7][random(3)],
                _ => tables + random(image.len() - tables),
            };
            image[index] = [0, 1, 4, 0x18, 0x7F, 0x80, 0xFF, random(256) as u8][random(8)];
        }
        // An image that needs more memory than there is.
        let storage = MemoryStorage::new(image.clone());
        if RomFsFileSystem::required_memory_size(&storage).is_ok_and(|size| size > 0x10_0000) {
            continue;
        }
        for file_system in open(image) {
            let Ok(file_system) = file_system else {
                continue;
            };
            let _ = contents_with_limit(&file_system);
            for name in ["/file", "/a/b/c/deep", "/a/none"] {
                let _ = file_system.entry_type(path(name));
                let Ok(file) = file_system.open_file(path(name), OpenMode::READ) else {
                    continue;
                };
                let _ = file.read(random(8) as i64, &mut [0; 0x20], ReadOption::empty());
                let _ = file.query_range(random(8) as i64, i64::MAX);
            }
        }
    }
}

/// Lists some directories. A damaged directory can be in itself, so there can be too many.
fn contents_with_limit(file_system: &RomFsFileSystem) -> Result {
    let mut names = vec!["/".to_string()];
    for _ in 0..20 {
        let Some(name) = names.pop() else {
            break;
        };
        let Ok(path) = PathBuf::new(name.as_bytes(), PathFlags::empty()) else {
            continue;
        };
        let directory = file_system.open_directory(path.as_path(), OpenDirectoryMode::ALL)?;
        directory.entry_count()?;
        let mut entries = [DirectoryEntry::default(); 3];
        loop {
            let count = directory.read(&mut entries)?;
            if count == 0 {
                break;
            }
            for entry in &entries[..count] {
                if let Ok(child) = str::from_utf8(entry.name())
                    && entry.entry_type() == DirectoryEntryType::DIRECTORY
                {
                    names.push(format!("{}/{child}", name.trim_end_matches('/')));
                }
            }
        }
    }
    Ok(())
}

#[test]
fn directories_in_themselves_end() {
    let mut image = build();
    let information: RomFileSystemInformation = bytemuck::pod_read_unaligned(&image[..0x50]);
    let start = information.directory_entry_offset as usize;
    // The entry of the root takes 0x18 bytes, and "/a" has the next one. Its first directory is at
    // offset 8, which becomes "/a" itself.
    let a = 0x18;
    image[start + a + 8..][..4].copy_from_slice(&(a as u32).to_le_bytes());
    let [file_system, _] = open(image);
    let result = contents(&file_system.unwrap(), Path::ROOT);
    assert!(result.is_err(), "{result:?}");
}

#[test]
fn a_root_in_itself_ends() {
    // The first directory in the root is the root.
    let none = u32::MAX;
    let root = [0, none, 0, none, none, 0];
    let information = RomFileSystemInformation {
        size: 0x50,
        directory_bucket_offset: 0x50,
        directory_bucket_size: 4,
        directory_entry_offset: 0x54,
        directory_entry_size: 0x18,
        file_bucket_offset: 0x6C,
        file_bucket_size: 4,
        file_entry_offset: 0x70,
        file_entry_size: 0,
        body_offset: 0x70,
    };
    let mut image = bytemuck::bytes_of(&information).to_vec();
    image.extend([0; 4]);
    image.extend(root.iter().flat_map(|number| number.to_le_bytes()));
    image.extend(none.to_le_bytes());
    let [file_system, _] = open(image);
    let result = contents(&file_system.unwrap(), Path::ROOT);
    assert_eq!(result, Err(fs::INVALID_PATH_FORMAT));
}
