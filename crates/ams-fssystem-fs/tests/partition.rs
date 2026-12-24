// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Partition images that are built here, whole and damaged.

mod common;

use std::sync::{Arc, Mutex};

use ams_crypto::sha256;
use ams_fs::*;
use ams_fssystem_fs::{PartitionFileSystem, PartitionFileSystemMeta, PartitionFormat};
use ams_results::{Error, Result, fs};
use common::{contents, path, read_file};

const FORMATS: [PartitionFormat; 2] = [PartitionFormat::Plain, PartitionFormat::Sha256];

/// Files with a name, the bytes and the size of the part with a hash.
type Files<'a> = &'a [(&'a [u8], &'a [u8], u32)];

/// Builds an image. The names have zeros after them if `names_end_with_zero`.
fn build(format: PartitionFormat, files: Files<'_>, names_end_with_zero: bool) -> Vec<u8> {
    let mut entries = Vec::new();
    let mut names = Vec::new();
    let mut data: Vec<u8> = Vec::new();
    for (name, bytes, hash_size) in files {
        entries.extend((data.len() as u64).to_le_bytes());
        entries.extend((bytes.len() as u64).to_le_bytes());
        entries.extend((names.len() as u32).to_le_bytes());
        match format {
            PartitionFormat::Plain => entries.extend([0; 4]),
            PartitionFormat::Sha256 => {
                entries.extend(hash_size.to_le_bytes());
                entries.extend(0u64.to_le_bytes());
                entries.extend(sha256(&bytes[..*hash_size as usize]));
            }
        }
        names.extend(*name);
        if names_end_with_zero {
            names.push(0);
        }
        data.extend(*bytes);
    }
    let signature = match format {
        PartitionFormat::Plain => b"PFS0",
        PartitionFormat::Sha256 => b"HFS0",
    };
    let mut image = signature.to_vec();
    image.extend((files.len() as u32).to_le_bytes());
    image.extend((names.len() as u32).to_le_bytes());
    image.extend([0; 4]);
    image.extend(entries);
    image.extend(names);
    image.extend(data);
    image
}

fn open(image: Vec<u8>, format: PartitionFormat) -> Result<PartitionFileSystem> {
    PartitionFileSystem::new(Arc::new(MemoryStorage::new(image)), format)
}

fn long_file() -> Vec<u8> {
    (0..0x1234u32).map(|i| (i * 7) as u8).collect()
}

#[test]
fn files_are_found_and_read() {
    let long = long_file();
    let files: Files<'_> = &[
        (b"first", &long, 0x700),
        (b"empty", b"", 0),
        (b"last.bin", b"text", 4),
    ];
    for format in FORMATS {
        let image = build(format, files, true);
        let file_system = open(image.clone(), format).unwrap();
        let expected = [
            ("empty".into(), Some(vec![])),
            ("first".into(), Some(long.clone())),
            ("last.bin".into(), Some(b"text".to_vec())),
        ];
        assert_eq!(contents(&file_system, Path::ROOT).unwrap(), expected);
        assert_eq!(file_system.meta().entry_count(), 3);
        assert_eq!(file_system.meta().entry_name(2), Some(&b"last.bin"[..]));
        assert_eq!(file_system.meta().entry_name(3), None);

        let offset = file_system.file_base_offset(path("/last.bin")).unwrap();
        assert_eq!(&image[offset as usize..], b"text");

        assert_eq!(
            file_system.entry_type(Path::ROOT),
            Ok(DirectoryEntryType::DIRECTORY)
        );
        assert_eq!(
            file_system.entry_type(path("/first")),
            Ok(DirectoryEntryType::FILE)
        );
        for missing in ["/firs", "/first1", "/first/a", "/FIRST"] {
            let result = file_system.open_file(path(missing), OpenMode::READ);
            assert_eq!(result.err(), Some(fs::PATH_NOT_FOUND));
            assert_eq!(
                file_system.entry_type(path(missing)),
                Err(fs::PATH_NOT_FOUND)
            );
        }
        assert_eq!(
            file_system.entry_type(Path::EMPTY),
            Err(fs::INVALID_PATH_FORMAT)
        );
        let files = file_system.open_directory(path("/first"), OpenDirectoryMode::ALL);
        assert_eq!(files.err(), Some(fs::PATH_NOT_FOUND));
        let directories = file_system
            .open_directory(Path::ROOT, OpenDirectoryMode::DIRECTORY)
            .unwrap();
        assert_eq!(directories.entry_count(), Ok(0));
        assert_eq!(directories.read(&mut [DirectoryEntry::default()]), Ok(0));
    }
}

#[test]
fn hashes_are_checked_whenever_a_part_of_them_is_read() {
    let long = long_file();
    let image = build(PartitionFormat::Sha256, &[(b"a", &long, 0x700)], true);
    let start = image.len() - long.len();
    let read = |image: &[u8], offset: i64, size: usize| -> (Result<usize>, Vec<u8>) {
        let file_system = open(image.to_vec(), PartitionFormat::Sha256).unwrap();
        let file = file_system.open_file(path("/a"), OpenMode::READ).unwrap();
        let mut buffer = vec![0xAA; size];
        (file.read(offset, &mut buffer, ReadOption::empty()), buffer)
    };

    let mut damaged = image.clone();
    damaged[start + 0x6FF] ^= 1;
    let wrong = Err(fs::SHA256_PARTITION_HASH_VERIFICATION_FAILED);
    for (offset, size) in [
        (0, 1),
        (0, 0x700),
        (0, 0x701),
        (0, 0x2000),
        (0x1FF, 2),
        (0x200, 0x200),
        (0x3FF, 0x301),
        (0x6FF, 1),
    ] {
        let (result, buffer) = read(&image, offset, size);
        let expected = &long[offset as usize..long.len().min(offset as usize + size)];
        assert_eq!(result, Ok(expected.len()));
        assert_eq!(&buffer[..expected.len()], expected);
        assert!(buffer[expected.len()..].iter().all(|&byte| byte == 0xAA));

        let (result, buffer) = read(&damaged, offset, size);
        assert_eq!(result, wrong);
        assert!(buffer[..expected.len()].iter().all(|&byte| byte == 0));
    }
    // Behind the part with a hash nothing is checked.
    let (result, buffer) = read(&damaged, 0x700, 0x10);
    assert_eq!((result, &buffer[..]), (Ok(0x10), &long[0x700..0x710]));

    // A read must have all of the part, or be inside of it.
    let wrong = Err(fs::INVALID_SHA256_PARTITION_HASH_TARGET);
    assert_eq!(read(&image, 1, 0x700).0, wrong);
    assert_eq!(read(&image, 0x6FF, 2).0, wrong);
    let mut other = image.clone();
    // The offset of the part.
    other[0x28] = 1;
    assert_eq!(read(&other, 0, 0x10).0, wrong);
    let mut other = image.clone();
    // The size of the part, which is larger than the file now.
    other[0x10 + 0x14 + 2] = 1;
    assert_eq!(read(&other, 0, 0x10).0, wrong);
    assert_eq!(read(&image, 0x1235, 1).0, Err(fs::OUT_OF_RANGE));
}

#[test]
fn metadata_can_have_a_hash() {
    let format = PartitionFormat::Sha256;
    let image = build(format, &[(b"a", b"text", 4)], true);
    let storage = Arc::new(MemoryStorage::new(image.clone()));
    let size = PartitionFileSystemMeta::query_size(&storage, format).unwrap();
    assert_eq!(size, image.len() - 4);

    let hash = sha256(&image[..size]);
    let meta = PartitionFileSystemMeta::read_with_hash(&storage, &hash, None).unwrap();
    assert_eq!(meta.size(), size);
    let file_system = PartitionFileSystem::with_meta(storage.clone(), meta).unwrap();
    assert_eq!(read_file(&file_system, path("/a")).unwrap(), b"text");

    let read = |suffix| PartitionFileSystemMeta::read_with_hash(&storage, &hash, suffix).err();
    assert_eq!(
        read(Some(1)),
        Some(fs::SHA256_PARTITION_HASH_VERIFICATION_FAILED)
    );
    let mut long = image[..size].to_vec();
    long.push(1);
    let hash = sha256(&long);
    PartitionFileSystemMeta::read_with_hash(&storage, &hash, Some(1)).unwrap();
}

/// Remembers the operations.
struct Recorder(MemoryStorage<Vec<u8>>, Mutex<Vec<(OperationId, i64, i64)>>);

impl Storage for Recorder {
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        self.0.read(offset, buffer)
    }

    fn write(&self, offset: i64, buffer: &[u8]) -> Result {
        self.0.write(offset, buffer)
    }

    fn flush(&self) -> Result {
        Err(fs::NOT_IMPLEMENTED)
    }

    fn set_size(&self, size: i64) -> Result {
        self.0.set_size(size)
    }

    fn size(&self) -> Result<i64> {
        self.0.size()
    }

    fn operate_range(
        &self,
        _output: &mut [u8],
        operation: OperationId,
        offset: i64,
        size: i64,
        _input: &[u8],
    ) -> Result {
        self.1.lock().unwrap().push((operation, offset, size));
        Ok(())
    }
}

#[test]
fn files_keep_their_size() {
    let image = build(PartitionFormat::Plain, &[(b"a", b"text", 0)], true);
    let start = image.len() as i64 - 4;
    let storage = Arc::new(Recorder(MemoryStorage::new(image), Mutex::default()));
    let file_system = PartitionFileSystem::new(storage.clone(), PartitionFormat::Plain).unwrap();
    let open = |mode| file_system.open_file(path("/a"), mode).unwrap();
    let no_option = WriteOption::empty();

    let writer = open(OpenMode::WRITE | OpenMode::ALLOW_APPEND);
    writer.write(1, b"es", no_option).unwrap();
    let unsupported = Err(fs::UNSUPPORTED_WRITE_FOR_PARTITION_FILE);
    assert_eq!(writer.write(3, b"es", no_option), unsupported);
    assert_eq!(writer.set_size(1), unsupported);
    assert_eq!(writer.flush(), Err(fs::NOT_IMPLEMENTED));
    assert_eq!(
        writer.read(0, &mut [0], ReadOption::empty()),
        Err(fs::READ_NOT_PERMITTED)
    );
    assert_eq!(writer.invalidate(0, 1), Err(fs::READ_NOT_PERMITTED));
    assert_eq!(
        open(OpenMode::WRITE).write(3, b"es", no_option),
        Err(fs::FILE_EXTENSION_WITHOUT_OPEN_MODE_ALLOW_APPEND)
    );

    let reader = open(OpenMode::READ);
    assert_eq!(read_file(&file_system, path("/a")).unwrap(), b"test");
    assert_eq!(
        reader.write(0, b"a", no_option),
        Err(fs::WRITE_NOT_PERMITTED)
    );
    assert_eq!(reader.set_size(1), Err(fs::WRITE_NOT_PERMITTED));
    reader.flush().unwrap();

    let unsupported = Err(fs::UNSUPPORTED_OPERATE_RANGE_FOR_PARTITION_FILE);
    assert_eq!(open(OpenMode::READ_WRITE).invalidate(0, 1), unsupported);
    let fill = reader.operate_range(&mut [], OperationId::FILL_ZERO, 0, 1, &[]);
    assert_eq!(fill, unsupported);
    reader.invalidate(1, 2).unwrap();
    reader.query_range(1, 3).unwrap();
    let expected = [
        (OperationId::INVALIDATE, 0, i64::MAX),
        (OperationId::QUERY_RANGE, start + 1, 3),
    ];
    assert_eq!(*storage.1.lock().unwrap(), expected);
    for (offset, size, error) in [
        (-1, 1, fs::OUT_OF_RANGE),
        (5, 0, fs::OUT_OF_RANGE),
        (1, 4, fs::INVALID_SIZE),
        (1, i64::MAX, fs::INVALID_SIZE),
        (1, -1, fs::INVALID_SIZE),
    ] {
        assert_eq!(reader.query_range(offset, size), Err(error));
    }

    let unsupported = Err(fs::UNSUPPORTED_WRITE_FOR_PARTITION_FILE_SYSTEM);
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
        Err(fs::UNSUPPORTED_COMMIT_PROVISIONALLY_FOR_PARTITION_FILE_SYSTEM)
    );
    file_system.commit().unwrap();
}

#[test]
fn damaged_metadata_has_result_codes() {
    let files: Files<'_> = &[(b"name", b"text", 4), (b"last", b"more", 0)];
    let error = |image: Vec<u8>, format| -> Error { open(image, format).err().unwrap() };
    let image = build(PartitionFormat::Plain, files, false);
    let hashed = build(PartitionFormat::Sha256, files, false);
    assert_eq!(
        error(hashed.clone(), PartitionFormat::Plain),
        fs::PARTITION_SIGNATURE_VERIFICATION_FAILED
    );
    assert_eq!(
        error(image.clone(), PartitionFormat::Sha256),
        fs::SHA256_PARTITION_SIGNATURE_VERIFICATION_FAILED
    );
    assert_eq!(
        error(image[..0xF].to_vec(), PartitionFormat::Plain),
        fs::OUT_OF_RANGE
    );
    assert_eq!(
        error(image[..0x40].to_vec(), PartitionFormat::Plain),
        fs::OUT_OF_RANGE
    );
    let mut negative = image.clone();
    negative[7] = 0x80;
    assert_eq!(
        error(negative, PartitionFormat::Plain),
        fs::ALLOCATION_MEMORY_FAILED_IN_PARTITION_FILE_SYSTEM_META_A
    );

    // The name of the last file ends with the metadata. A path that goes on finds it too.
    let file_system = open(image.clone(), PartitionFormat::Plain).unwrap();
    for name in ["/last", "/lastly"] {
        assert_eq!(read_file(&file_system, path(name)).unwrap(), b"more");
    }

    // A name outside of the names: every file that comes later is taken for the first one.
    let mut outside = image;
    outside[0x10 + 0x18 + 0x10] = 8;
    let file_system = open(outside, PartitionFormat::Plain).unwrap();
    assert_eq!(read_file(&file_system, path("/last")).unwrap(), b"text");
    let directory = file_system
        .open_directory(Path::ROOT, OpenDirectoryMode::ALL)
        .unwrap();
    let mut entries = [DirectoryEntry::default(); 2];
    assert_eq!(directory.read(&mut entries), Ok(2));
    assert_eq!(entries[0].name(), b"namelast");
    assert_eq!(entries[1].name(), b"");
}

#[test]
fn random_damage_never_panics() {
    let files: Files<'_> = &[(b"name", b"text", 4), (b"other", b"more text", 3)];
    let mut state = 1u64;
    let mut random = |end: usize| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (state >> 33) as usize % end
    };
    for format in FORMATS {
        let image = build(format, files, true);
        for _ in 0..5000 {
            let mut image = image.clone();
            for _ in 0..=random(4) {
                // Not the high bytes of the sizes, as this has no limit for its memory.
                let index = match random(4) {
                    0 => [4, 8, 9][random(3)],
                    _ => 0x10 + random(image.len() - 0x10),
                };
                image[index] = [0, 1, 0x7F, 0x80, 0xFF, random(256) as u8][random(6)];
            }
            let Ok(file_system) = open(image, format) else {
                continue;
            };
            let mode = OpenDirectoryMode::ALL;
            let directory = file_system.open_directory(Path::ROOT, mode).unwrap();
            let _ = directory.read(&mut [DirectoryEntry::default(); 8]);
            for name in ["/name", "/other", "/"] {
                let Ok(file) = file_system.open_file(path(name), OpenMode::READ_WRITE) else {
                    continue;
                };
                let mut buffer = [0; 0x20];
                let size = random(0x20);
                for offset in [0, 1, random(8) as i64, i64::MAX - 0x20] {
                    let _ = file.read(offset, &mut buffer[..size], ReadOption::empty());
                    let _ = file.write(offset, &buffer[..size], WriteOption::empty());
                    let _ = file.query_range(offset, size as i64);
                }
            }
        }
    }
}
