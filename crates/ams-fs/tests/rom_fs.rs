// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

mod common;

use std::sync::{Arc, Mutex};

use ams_fs::rom::RomFileSystemInformation;
use ams_fs::*;
use ams_results::{Error, Result, fs};
use common::rom_fs_image;

const LATIN: &[u8] = b"abcdefgh";
const LAST: &[u8] = b"the end";

fn image() -> Vec<u8> {
    rom_fs_image(
        &["/font", "/empty"],
        &[("/font/latin", LATIN), ("/font/none", b""), ("/last", LAST)],
    )
}

fn storage(image: Vec<u8>) -> Arc<dyn Storage> {
    Arc::new(MemoryStorage::new(image))
}

fn open(image: Vec<u8>) -> Result<RomFsFileSystem> {
    RomFsFileSystem::new(storage(image))
}

fn open_with_cache(image: Vec<u8>) -> Result<RomFsFileSystem> {
    let image = storage(image);
    let size = RomFsFileSystem::cache_size(&*image)?;
    let cache = try_buffer(size, fs::ALLOCATION_MEMORY_FAILED_NEW)?;
    RomFsFileSystem::with_cache(image, cache)
}

/// Changes the header of an image.
fn change(change: impl FnOnce(&mut RomFileSystemInformation)) -> Vec<u8> {
    let mut image = image();
    let (header, _) = image.split_at_mut(size_of::<RomFileSystemInformation>());
    let mut information = bytemuck::pod_read_unaligned(header);
    change(&mut information);
    header.copy_from_slice(bytemuck::bytes_of(&information));
    image
}

fn path(path: &'static str) -> Path<'static> {
    Path::from_static(path)
}

fn list(file_system: &RomFsFileSystem, name: &'static str, mode: OpenDirectoryMode) -> Vec<String> {
    let directory = file_system.open_directory(path(name), mode).unwrap();
    let mut names = Vec::new();
    // Two at a time, so that a read ends between directories and files.
    let mut entries = [DirectoryEntry::default(); 2];
    loop {
        let count = directory.read(&mut entries).unwrap();
        names.extend(entries[..count].iter().map(|entry| {
            let name = str::from_utf8(entry.name()).unwrap();
            format!("{name} {} {}", entry.entry_type().0, entry.file_size)
        }));
        if count < entries.len() {
            assert_eq!(directory.entry_count(), Ok(names.len() as i64));
            assert_eq!(directory.read(&mut entries), Ok(0));
            return names;
        }
    }
}

#[test]
fn files_and_directories_are_found() {
    for file_system in [open(image()).unwrap(), open_with_cache(image()).unwrap()] {
        assert_eq!(
            list(&file_system, "/", OpenDirectoryMode::ALL),
            ["font 0 0", "empty 0 0", "last 1 7"]
        );
        assert_eq!(
            list(&file_system, "/", OpenDirectoryMode::FILE),
            ["last 1 7"]
        );
        assert_eq!(
            list(&file_system, "/font", OpenDirectoryMode::ALL),
            ["latin 1 8", "none 1 0"]
        );
        assert!(list(&file_system, "/empty", OpenDirectoryMode::ALL).is_empty());

        for (name, expected) in [
            ("/", Ok(DirectoryEntryType::DIRECTORY)),
            ("/font", Ok(DirectoryEntryType::DIRECTORY)),
            ("/last", Ok(DirectoryEntryType::FILE)),
            ("/nothing", Err(fs::PATH_NOT_FOUND)),
            ("/nothing/a", Err(fs::PATH_NOT_FOUND)),
        ] {
            assert_eq!(file_system.entry_type(path(name)), expected, "{name}");
        }
        for name in ["/font", "/nothing", "/last/a"] {
            let file = file_system.open_file(path(name), OpenMode::READ);
            assert_eq!(file.err(), Some(fs::PATH_NOT_FOUND), "{name}");
        }
        let directory = file_system.open_directory(path("/last"), OpenDirectoryMode::ALL);
        assert_eq!(directory.err(), Some(fs::PATH_NOT_FOUND));
        assert_eq!(file_system.file_base_offset(path("/last")), Ok(0x8D8));
    }
}

#[test]
fn files_can_be_read() {
    let file_system = open(image()).unwrap();
    let latin = file_system
        .open_file(path("/font/latin"), OpenMode::READ)
        .unwrap();
    let last = file_system
        .open_file(path("/last"), OpenMode::READ)
        .unwrap();
    // Files do not need the file system.
    drop(file_system);

    let mut buffer = [0xFF; 10];
    assert_eq!(latin.size(), Ok(8));
    assert_eq!(latin.read(2, &mut buffer, ReadOption::empty()), Ok(6));
    // Nothing of the next file is in the buffer.
    assert_eq!(&buffer, b"cdefgh\xFF\xFF\xFF\xFF");
    assert_eq!(latin.read(8, &mut buffer, ReadOption::empty()), Ok(0));
    assert_eq!(
        latin.read(9, &mut buffer, ReadOption::empty()),
        Err(fs::OUT_OF_RANGE)
    );
    assert_eq!(last.read(0, &mut buffer, ReadOption::empty()), Ok(7));
    assert_eq!(&buffer[..7], LAST);
}

#[test]
fn nothing_can_change() {
    let file_system = open(image()).unwrap();
    let error = Err(fs::UNSUPPORTED_WRITE_FOR_ROM_FS_FILE_SYSTEM);
    let (old, new) = (path("/last"), path("/new"));
    assert_eq!(
        file_system.create_file(new, 0, CreateOption::empty()),
        error
    );
    assert_eq!(file_system.delete_file(old), error);
    assert_eq!(file_system.create_directory(new), error);
    assert_eq!(file_system.delete_directory(old), error);
    assert_eq!(file_system.delete_directory_recursively(old), error);
    assert_eq!(file_system.clean_directory_recursively(old), error);
    assert_eq!(file_system.rename_file(old, new), error);
    assert_eq!(file_system.rename_directory(old, new), error);
    assert_eq!(file_system.commit(), Ok(()));
    assert_eq!(file_system.free_space_size(old), Ok(0));
    assert_eq!(
        file_system.total_space_size(old),
        Err(fs::UNSUPPORTED_GET_TOTAL_SPACE_SIZE_FOR_ROM_FS_FILE_SYSTEM)
    );
    for mode in [OpenMode::WRITE, OpenMode::READ_WRITE, OpenMode::ALL] {
        let file = file_system.open_file(old, mode);
        assert_eq!(file.err(), Some(fs::INVALID_OPEN_MODE));
    }

    let file = file_system.open_file(old, OpenMode::READ).unwrap();
    let error = Err(fs::UNSUPPORTED_WRITE_FOR_ROM_FS_FILE);
    assert_eq!(file.write(0, b"a", WriteOption::empty()), error);
    assert_eq!(file.set_size(1), error);
    assert_eq!(file.flush(), Ok(()));
}

/// Remembers ranges and fails to read after an error is set.
struct TestStorage {
    bytes: MemoryStorage<Vec<u8>>,
    error: Mutex<Option<Error>>,
    ranges: Mutex<Vec<(OperationId, i64, i64)>>,
}

impl Storage for TestStorage {
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        match *self.error.lock().unwrap() {
            Some(error) => Err(error),
            None => self.bytes.read(offset, buffer),
        }
    }

    fn write(&self, offset: i64, buffer: &[u8]) -> Result {
        self.bytes.write(offset, buffer)
    }

    fn flush(&self) -> Result {
        Ok(())
    }

    fn set_size(&self, size: i64) -> Result {
        self.bytes.set_size(size)
    }

    fn size(&self) -> Result<i64> {
        self.bytes.size()
    }

    fn operate_range(
        &self,
        _output: &mut [u8],
        operation: OperationId,
        offset: i64,
        size: i64,
        _input: &[u8],
    ) -> Result {
        self.ranges.lock().unwrap().push((operation, offset, size));
        Ok(())
    }
}

fn test_storage() -> Arc<TestStorage> {
    Arc::new(TestStorage {
        bytes: MemoryStorage::new(image()),
        error: Mutex::new(None),
        ranges: Mutex::new(Vec::new()),
    })
}

#[test]
fn ranges_are_inside_of_the_file() {
    let storage = test_storage();
    let file_system = RomFsFileSystem::new(storage.clone()).unwrap();
    let file = file_system
        .open_file(path("/font/latin"), OpenMode::READ)
        .unwrap();
    file.invalidate(5, 1).unwrap();
    for (offset, size) in [(0, 8), (2, 100), (2, 3), (3, i64::MAX), (4, -1), (8, 1)] {
        file.query_range(offset, size).unwrap();
    }
    let query = OperationId::QUERY_RANGE;
    assert_eq!(
        *storage.ranges.lock().unwrap(),
        [
            (OperationId::INVALIDATE, 0, i64::MAX),
            (query, 0x8D0, 8),
            (query, 0x8D2, 6),
            (query, 0x8D2, 3),
            (query, 0x8D3, 5),
            (query, 0x8D4, 4),
            (query, 0x8D8, 0),
        ]
    );
    assert_eq!(file.query_range(-1, 1).err(), Some(fs::INVALID_OFFSET));
    assert_eq!(file.query_range(9, 1).err(), Some(fs::OUT_OF_RANGE));
    assert_eq!(
        file.operate_range(&mut [], OperationId::FILL_ZERO, 0, 1, &[]),
        Err(fs::UNSUPPORTED_OPERATE_RANGE_FOR_ROM_FS_FILE)
    );
}

#[test]
fn errors_below_the_image_are_converted() {
    let storage = test_storage();
    let file_system = RomFsFileSystem::new(storage.clone()).unwrap();
    let file = file_system
        .open_file(path("/last"), OpenMode::READ)
        .unwrap();
    for (error, expected) in [
        (fs::UNSUPPORTED_VERSION, fs::UNSUPPORTED_ROM_VERSION),
        (fs::INVALID_ACID, fs::INVALID_ROM_ACID),
        (fs::INVALID_NCA_HEADER, fs::NCA_CORRUPTED.into()),
        (
            fs::UNCLEARED_REAL_DATA_VERIFICATION_FAILED,
            fs::UNCLEARED_ROM_REAL_DATA_VERIFICATION_FAILED,
        ),
        (
            fs::GPT_HEADER_VERIFICATION_FAILED,
            fs::ROM_GPT_HEADER_VERIFICATION_FAILED,
        ),
        (
            fs::INVALID_PARTITION_ENTRY_OFFSET,
            fs::INVALID_ROM_PARTITION_ENTRY_OFFSET,
        ),
        (fs::EX_FAT_UNAVAILABLE, fs::EX_FAT_UNAVAILABLE),
        (fs::HOST_FILE_CORRUPTED, fs::ROM_HOST_FILE_CORRUPTED),
        (
            fs::INVALID_ALLOCATION_TABLE_BLOCK,
            fs::INVALID_ROM_ALLOCATION_TABLE_BLOCK,
        ),
        (fs::PROGRAM_INFO_NOT_FOUND, fs::PATH_NOT_FOUND),
        (fs::PERMISSION_DENIED.into(), fs::TARGET_LOCKED),
        (fs::INCOMPATIBLE_PATH, fs::PATH_NOT_FOUND),
        (fs::SD_CARD_NOT_PRESENT, fs::SD_CARD_NOT_PRESENT),
    ] {
        *storage.error.lock().unwrap() = Some(error);
        let read = file.read(0, &mut [0; 1], ReadOption::empty());
        assert_eq!(read, Err(expected));
        let again = RomFsFileSystem::new(storage.clone());
        assert_eq!(again.err(), Some(expected));
    }
}

#[test]
fn damaged_images_give_errors() {
    assert_eq!(open(vec![0; 0x4F]).err(), Some(fs::OUT_OF_RANGE));

    let sized = |size| change(|information| information.file_entry_size = size);
    for size in [-1, i64::MIN, i64::MAX] {
        assert!(open_with_cache(sized(size)).is_err());
    }
    assert_eq!(open(sized(-1)).err(), Some(fs::INVALID_SIZE));
    assert_eq!(open_with_cache(sized(-1)).err(), Some(fs::INVALID_SIZE));
    let moved = change(|information| information.directory_entry_offset = -4);
    assert_eq!(open(moved).err(), Some(fs::INVALID_OFFSET));

    let size = RomFsFileSystem::cache_size(&*storage(image())).unwrap();
    let small = RomFsFileSystem::with_cache(storage(image()), vec![0; size - 1]);
    assert_eq!(small.err(), Some(fs::PRECONDITION_VIOLATION.into()));

    // The bytes of files are outside of the image, or have no offset at all.
    for body_offset in [i64::MAX, i64::MIN, -0x10] {
        let image = change(|information| information.body_offset = body_offset);
        let file = open(image)
            .unwrap()
            .open_file(path("/last"), OpenMode::READ);
        assert_eq!(file.err(), Some(fs::ROM_CORRUPTED.into()));
    }
    let image = change(|information| information.body_offset += 1);
    let file = open(image)
        .unwrap()
        .open_file(path("/last"), OpenMode::READ);
    let read = file.unwrap().read(0, &mut [0; 7], ReadOption::empty());
    assert_eq!(read, Err(fs::OUT_OF_RANGE));
}
