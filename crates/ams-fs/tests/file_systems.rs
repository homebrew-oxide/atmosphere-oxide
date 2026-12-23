// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use std::sync::{Arc, Mutex};

use ams_fs::*;
use ams_results::{Result, fs};

type Bytes = Arc<Mutex<Vec<u8>>>;

struct TestFile {
    bytes: Bytes,
    mode: OpenMode,
}

impl File for TestFile {
    fn do_read(&self, offset: i64, buffer: &mut [u8], _option: ReadOption) -> Result<usize> {
        let size = dry_read(self, offset, buffer.len(), self.mode)?;
        let offset = offset as usize;
        buffer[..size].copy_from_slice(&self.bytes.lock().unwrap()[offset..offset + size]);
        Ok(size)
    }

    fn do_write(&self, offset: i64, buffer: &[u8], _option: WriteOption) -> Result {
        let end = offset as usize + buffer.len();
        if dry_write(self, offset, buffer.len(), self.mode)? {
            self.bytes.lock().unwrap().resize(end, 0);
        }
        self.bytes.lock().unwrap()[offset as usize..end].copy_from_slice(buffer);
        Ok(())
    }

    fn do_flush(&self) -> Result {
        Err(fs::NOT_IMPLEMENTED)
    }

    fn do_set_size(&self, size: i64) -> Result {
        dry_set_size(self.mode)?;
        self.bytes.lock().unwrap().resize(size as usize, 0);
        Ok(())
    }

    fn do_size(&self) -> Result<i64> {
        Ok(self.bytes.lock().unwrap().len() as i64)
    }

    fn do_operate_range(
        &self,
        output: &mut [u8],
        _operation: OperationId,
        _offset: i64,
        _size: i64,
        _input: &[u8],
    ) -> Result {
        output.fill(1);
        Ok(())
    }
}

struct TestDirectory;

impl Directory for TestDirectory {
    fn do_read(&self, entries: &mut [DirectoryEntry]) -> Result<usize> {
        entries[0] = DirectoryEntry::new(b"file", DirectoryEntryType::FILE, 9);
        Ok(1)
    }

    fn do_entry_count(&self) -> Result<i64> {
        Ok(1)
    }
}

/// A file system with one file at any path.
#[derive(Default)]
struct OneFile(Bytes);

impl FileSystem for OneFile {
    fn do_create_file(&self, _path: Path<'_>, size: i64, _option: CreateOption) -> Result {
        self.0.lock().unwrap().resize(size as usize, 0);
        Ok(())
    }

    fn do_delete_file(&self, _path: Path<'_>) -> Result {
        Ok(())
    }

    fn do_create_directory(&self, _path: Path<'_>) -> Result {
        Ok(())
    }

    fn do_delete_directory(&self, _path: Path<'_>) -> Result {
        Ok(())
    }

    fn do_delete_directory_recursively(&self, _path: Path<'_>) -> Result {
        Ok(())
    }

    fn do_rename_file(&self, _old_path: Path<'_>, _new_path: Path<'_>) -> Result {
        Ok(())
    }

    fn do_rename_directory(&self, _old_path: Path<'_>, _new_path: Path<'_>) -> Result {
        Ok(())
    }

    fn do_entry_type(&self, _path: Path<'_>) -> Result<DirectoryEntryType> {
        Ok(DirectoryEntryType::FILE)
    }

    fn do_open_file(&self, _path: Path<'_>, mode: OpenMode) -> Result<Box<dyn File>> {
        let bytes = self.0.clone();
        Ok(Box::new(TestFile { bytes, mode }))
    }

    fn do_open_directory(
        &self,
        _path: Path<'_>,
        _mode: OpenDirectoryMode,
    ) -> Result<Box<dyn Directory>> {
        Ok(Box::new(TestDirectory))
    }

    fn do_commit(&self) -> Result {
        Err(fs::TARGET_LOCKED)
    }

    fn do_clean_directory_recursively(&self, _path: Path<'_>) -> Result {
        Ok(())
    }
}

const PATH: Path<'_> = Path::from_static("/file");

#[test]
fn files_check_their_arguments() {
    let file_system = OneFile::default();
    file_system
        .create_file(PATH, 8, CreateOption::empty())
        .unwrap();
    let file = file_system.open_file(PATH, OpenMode::READ_WRITE).unwrap();
    let mut buffer = [0; 6];
    let none = ReadOption::empty();

    assert_eq!(file.read(4, &mut buffer, none), Ok(4));
    assert_eq!(file.read(8, &mut buffer, none), Ok(0));
    assert_eq!(file.read(9, &mut buffer, none), Err(fs::OUT_OF_RANGE));
    assert_eq!(file.read(-1, &mut buffer, none), Err(fs::OUT_OF_RANGE));
    assert_eq!(
        file.read(i64::MAX, &mut buffer, none),
        Err(fs::OUT_OF_RANGE)
    );
    assert_eq!(file.read(-1, &mut [], none), Ok(0));

    let none = WriteOption::empty();
    assert_eq!(file.write(2, b"123456", none), Ok(()));
    assert_eq!(
        file.write(3, b"123456", none),
        Err(fs::FILE_EXTENSION_WITHOUT_OPEN_MODE_ALLOW_APPEND)
    );
    assert_eq!(file.write(-1, b"1", none), Err(fs::OUT_OF_RANGE));
    assert_eq!(file.write(-1, b"", none), Ok(()));
    assert_eq!(
        file.write(0, b"", WriteOption::FLUSH),
        Err(fs::NOT_IMPLEMENTED)
    );
    assert_eq!(file.set_size(-1), Err(fs::OUT_OF_RANGE));

    let file = file_system
        .open_file(PATH, OpenMode::WRITE | OpenMode::ALLOW_APPEND)
        .unwrap();
    assert_eq!(file.write(8, b"789", none), Ok(()));
    assert_eq!(file.size(), Ok(11));
    assert_eq!(
        file.read(0, &mut buffer, ReadOption::empty()),
        Err(fs::READ_NOT_PERMITTED)
    );
}

#[test]
fn file_systems_check_their_arguments() {
    let file_system = OneFile::default();
    assert_eq!(
        file_system.create_file(PATH, -1, CreateOption::empty()),
        Err(fs::OUT_OF_RANGE)
    );
    for mode in [
        OpenMode::empty(),
        OpenMode::ALLOW_APPEND,
        OpenMode::from_bits_retain(9),
    ] {
        assert_eq!(
            file_system.open_file(PATH, mode).err(),
            Some(fs::INVALID_OPEN_MODE)
        );
    }
    for (mode, is_valid) in [
        (0, false),
        (1, true),
        (3, true),
        (4, false),
        (7, false),
        (1 << 31, false),
        (1 << 31 | 2, true),
    ] {
        let directory = file_system.open_directory(PATH, OpenDirectoryMode::from_bits_retain(mode));
        assert_eq!(
            directory.err(),
            (!is_valid).then_some(fs::INVALID_OPEN_MODE),
            "{mode:#x}"
        );
    }
    assert_eq!(file_system.free_space_size(PATH), Err(fs::NOT_IMPLEMENTED));
    assert_eq!(file_system.flush(), Err(fs::NOT_IMPLEMENTED));
}

#[test]
fn directories_need_room_for_entries() {
    let directory = OneFile::default()
        .open_directory(PATH, OpenDirectoryMode::ALL)
        .unwrap();
    assert_eq!(directory.read(&mut []), Ok(0));
    let mut entries = [DirectoryEntry::default(); 2];
    assert_eq!(directory.read(&mut entries), Ok(1));
    assert_eq!(entries[0].name(), b"file");
    assert_eq!(entries[0].entry_type(), DirectoryEntryType::FILE);
    assert_eq!(entries[0].file_size, 9);
}

#[test]
fn entry_names_have_a_limit() {
    let entry = DirectoryEntry::new(&[b'a'; 0x400], DirectoryEntryType::DIRECTORY, 0);
    assert_eq!(entry.name(), [b'a'; 0x300]);
}

#[test]
fn read_only_file_systems() {
    let base = Arc::new(OneFile::default());
    base.create_file(PATH, 8, CreateOption::empty()).unwrap();
    let file_system: Arc<dyn FileSystem> = Arc::new(ReadOnlyFileSystem(base));

    let denied = Err(fs::UNSUPPORTED_WRITE_FOR_READ_ONLY_FILE_SYSTEM);
    assert_eq!(
        file_system.create_file(PATH, 0, CreateOption::empty()),
        denied
    );
    assert_eq!(file_system.delete_file(PATH), denied);
    assert_eq!(file_system.create_directory(PATH), denied);
    assert_eq!(file_system.delete_directory(PATH), denied);
    assert_eq!(file_system.delete_directory_recursively(PATH), denied);
    assert_eq!(file_system.clean_directory_recursively(PATH), denied);
    assert_eq!(file_system.rename_file(PATH, Path::ROOT), denied);
    assert_eq!(file_system.rename_directory(PATH, Path::ROOT), denied);
    assert_eq!(file_system.commit(), Ok(()));
    assert_eq!(file_system.free_space_size(PATH), Err(fs::NOT_IMPLEMENTED));
    assert_eq!(
        file_system.total_space_size(PATH),
        Err(fs::UNSUPPORTED_GET_TOTAL_SPACE_SIZE_FOR_READ_ONLY_FILE_SYSTEM)
    );
    assert_eq!(
        file_system.open_file(PATH, OpenMode::READ_WRITE).err(),
        Some(fs::INVALID_OPEN_MODE)
    );

    let file = file_system.open_file(PATH, OpenMode::READ).unwrap();
    assert_eq!(file.read(0, &mut [0; 4], ReadOption::empty()), Ok(4));
    assert_eq!(
        file.write(0, b"a", WriteOption::empty()),
        Err(fs::WRITE_NOT_PERMITTED)
    );
    assert_eq!(file.set_size(0), Err(fs::WRITE_NOT_PERMITTED));
    assert_eq!(file.flush(), Ok(()));
    assert_eq!(file.invalidate(0, 0), Ok(()));
    assert_eq!(
        file.operate_range(&mut [], OperationId::FILL_ZERO, 0, 0, &[]),
        Err(fs::UNSUPPORTED_OPERATE_RANGE_FOR_READ_ONLY_FILE)
    );
}

#[test]
fn files_can_be_storages() {
    let file_system = OneFile::default();
    file_system
        .create_file(PATH, 8, CreateOption::empty())
        .unwrap();
    let storage = FileStorage::open(&file_system, PATH, OpenMode::ALL).unwrap();
    let mut buffer = [0; 4];

    storage.write(4, b"text").unwrap();
    storage.read(4, &mut buffer).unwrap();
    assert_eq!(&buffer, b"text");
    storage.read(100, &mut []).unwrap();
    // The file could get longer, but the storage does not let it.
    assert_eq!(storage.write(5, &buffer), Err(fs::OUT_OF_RANGE));
    assert_eq!(storage.read(5, &mut buffer), Err(fs::OUT_OF_RANGE));
    assert_eq!(storage.read(-1, &mut buffer), Err(fs::INVALID_OFFSET));

    storage.set_size(9).unwrap();
    assert_eq!(storage.size(), Ok(9));
    storage.read(5, &mut buffer).unwrap();
    // The storage does not notice that someone else changes the file.
    file_system.0.lock().unwrap().truncate(6);
    assert_eq!(storage.size(), Ok(9));
    assert_eq!(storage.read(4, &mut buffer), Err(fs::OUT_OF_RANGE));

    storage.invalidate(0, 100).unwrap();
    assert_eq!(storage.query_range(0, 0), Ok(QueryRangeInfo::default()));
    assert_eq!(
        storage.query_range(0, 1).unwrap().speed_emulation_types,
        0x0101_0101
    );
    assert_eq!(storage.query_range(-1, 1), Err(fs::INVALID_OFFSET));
    assert_eq!(
        storage.operate_range(&mut buffer, OperationId::QUERY_RANGE, 0, 0, &[]),
        Err(fs::INVALID_SIZE)
    );
    assert_eq!(
        storage.operate_range(&mut buffer, OperationId::FILL_ZERO, 0, 1, &[]),
        Err(fs::UNSUPPORTED_OPERATE_RANGE_FOR_FILE_STORAGE)
    );
}
