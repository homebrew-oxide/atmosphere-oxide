// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Mounts file systems in memory. The names of the tests are different because all tests share the
//! mount table.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use ams_fs::path::ENTRY_NAME_LENGTH_MAX;
use ams_fs::*;
use ams_fs_client::*;
// `ams-fs` has functions with these names for file systems that are not mounted.
use ams_fs_client::{ensure_directory, has_directory, has_file};
use ams_results::{Result, fs};
use ams_svc_user::simulation;
use common::{Tree, assert_aborts};

/// Runs a test without the end of the program for unexpected errors.
fn run(test: impl FnOnce() + Send) {
    simulation::run(|| {
        set_enabled_auto_abort(false);
        test();
    });
}

fn mount(name: &str) -> Arc<Tree> {
    let tree = Arc::new(Tree::new());
    register(name, Box::new(tree.clone()), None).unwrap();
    tree
}

fn create(path: &str) {
    create_file(path, 0, CreateOption::empty()).unwrap();
}

#[test]
fn names_are_unique() {
    run(|| {
        mount("unique");
        let again = register("unique", Box::new(Tree::new()), None);
        assert_eq!(again, Err(fs::MOUNT_NAME_ALREADY_EXISTS));
        unmount("unique");
        mount("unique");
        unregister("unique");

        assert_aborts(fs::NOT_MOUNTED, || unmount("unique"));
        assert_aborts(fs::NOT_MOUNTED, || unregister("unique"));
    });
}

#[test]
fn names_have_a_limit() {
    run(|| {
        for name in ["", "sixteen_letters_"] {
            assert_aborts(fs::INVALID_MOUNT_NAME, || {
                register(name, Box::new(Tree::new()), None)
            });
        }
        mount("fifteen_letters");
        create("fifteen_letters:/a");
        assert_eq!(
            entry_type("sixteen_letters_:/a"),
            Err(fs::INVALID_MOUNT_NAME)
        );
        unmount("fifteen_letters");
    });
}

#[test]
fn paths_start_with_a_name() {
    run(|| {
        mount("start");
        create("start:/a");

        for path in ["start:/a", "start://a", "start:/./a", "start:/x/../a"] {
            assert_eq!(entry_type(path), Ok(DirectoryEntryType::FILE), "{path}");
        }
        assert_eq!(entry_type("start:\\a"), Ok(DirectoryEntryType::FILE));
        assert_eq!(entry_type("start:/a\0b"), Ok(DirectoryEntryType::FILE));
        assert_eq!(entry_type("start:/"), Ok(DirectoryEntryType::DIRECTORY));

        for (path, error) in [
            ("", fs::INVALID_MOUNT_NAME),
            ("/a", fs::INVALID_MOUNT_NAME),
            (":/a", fs::INVALID_MOUNT_NAME),
            ("start", fs::INVALID_MOUNT_NAME),
            ("start:", fs::INVALID_PATH_FORMAT),
            ("start:a", fs::INVALID_PATH_FORMAT),
            ("other:/a", fs::NOT_MOUNTED),
            ("@Host:/a", fs::NOT_MOUNTED),
            ("C:/a", fs::NOT_MOUNTED),
            ("start:/../a", fs::DIRECTORY_UNOBTAINABLE),
            ("start:/b", fs::PATH_NOT_FOUND),
        ] {
            assert_eq!(entry_type(path), Err(error), "{path}");
        }
        unmount("start");
    });
}

#[test]
fn paths_have_a_limit() {
    run(|| {
        mount("limit");
        let longest = format!("limit:/{}", "a".repeat(ENTRY_NAME_LENGTH_MAX - 1));
        assert_eq!(entry_type(&longest), Err(fs::PATH_NOT_FOUND));
        assert_eq!(entry_type(longest + "a"), Err(fs::TOO_LONG_PATH));
        unmount("limit");
    });
}

#[test]
fn files_and_directories_change() {
    run(|| {
        mount("change");
        create_directory("change:/d").unwrap();
        create_file("change:/d/f", 3, CreateOption::empty()).unwrap();
        rename_file("change:/d/f", "change:/d/g").unwrap();
        rename_directory("change:/d", "change:/e").unwrap();
        assert_eq!(delete_directory("change:/e"), Err(fs::DIRECTORY_NOT_EMPTY));

        let mode = OpenDirectoryMode::ALL;
        let directory = open_directory("change:/e", mode).unwrap();
        assert_eq!(directory.entry_count(), Ok(1));
        let mut entries = [DirectoryEntry::default(); 2];
        assert_eq!(directory.read(&mut entries), Ok(1));
        assert_eq!(entries[0].name(), b"g");
        assert_eq!(entries[0].file_size, 3);
        drop(directory);

        assert_eq!(free_space_size("change:/e"), Ok(2));
        assert_eq!(total_space_size("change:/e"), Ok(0x1002));
        assert_eq!(set_concatenation_file_attribute("change:/e"), Ok(()));
        let time = file_time_stamp("change:/e/g").unwrap();
        assert_eq!(time, FileTimeStamp::new(1, 2, 3, true));

        clean_directory_recursively("change:/e").unwrap();
        assert_eq!(delete_file("change:/e/g"), Err(fs::PATH_NOT_FOUND));
        delete_directory("change:/e").unwrap();
        create_directory("change:/d").unwrap();
        create("change:/d/f");
        delete_file("change:/d/f").unwrap();
        create("change:/d/f");
        delete_directory_recursively("change:/d").unwrap();
        assert_eq!(entry_type("change:/d"), Err(fs::PATH_NOT_FOUND));
        unmount("change");
    });
}

#[test]
fn nothing_moves_to_other_file_systems() {
    run(|| {
        mount("here");
        mount("there");
        create("here:/a");
        let elsewhere = Err(fs::RENAME_TO_OTHER_FILE_SYSTEM);
        assert_eq!(rename_file("here:/a", "there:/a"), elsewhere);
        assert_eq!(rename_directory("here:/a", "there:/a"), elsewhere);
        assert_eq!(rename_file("here:/a", "nowhere:/a"), Err(fs::NOT_MOUNTED));
        unmount("here");
        unmount("there");
    });
}

#[test]
fn open_files_and_directories_keep_a_file_system_mounted() {
    run(|| {
        mount("open_file");
        create("open_file:/a");
        let file = open_file("open_file:/a", OpenMode::READ).unwrap();
        assert_eq!(file.open_mode(), OpenMode::READ);
        assert_aborts(fs::FILE_NOT_CLOSED, || unmount("open_file"));
        drop(file);

        mount("open_directory");
        let mode = OpenDirectoryMode::ALL;
        let directory = open_directory("open_directory:/", mode).unwrap();
        assert_aborts(fs::DIRECTORY_NOT_CLOSED, || unmount("open_directory"));
        drop(directory);
    });
}

#[test]
fn a_commit_needs_closed_files() {
    run(|| {
        mount("commit");
        create("commit:/a");
        let reader = open_file("commit:/a", OpenMode::READ).unwrap();
        commit("commit").unwrap();
        commit_save_data("commit").unwrap();
        assert_eq!(commit("other"), Err(fs::NOT_MOUNTED));

        let writer = open_file("commit:/a", OpenMode::ALL).unwrap();
        assert_aborts(fs::WRITE_MODE_FILE_NOT_CLOSED, || commit("commit"));
        drop(writer);
        commit("commit").unwrap();
        drop(reader);
        unmount("commit");
    });
}

#[test]
fn writes_need_a_flush() {
    run(|| {
        mount("flush");
        create("flush:/a");
        let open = || open_file("flush:/a", OpenMode::ALL).unwrap();

        let file = open();
        file.write(0, b"abc", WriteOption::empty()).unwrap();
        assert_aborts(fs::NEED_FLUSH, || drop(file));

        let file = open();
        file.write(0, b"abc", WriteOption::empty()).unwrap();
        file.flush().unwrap();
        drop(file);

        let file = open();
        file.write(0, b"abc", WriteOption::empty()).unwrap();
        file.write(0, b"abc", WriteOption::FLUSH).unwrap();
        drop(file);

        // A new size does not count as a write.
        let file = open();
        file.set_size(8).unwrap();
        assert_eq!(file.size(), Ok(8));
        drop(file);

        // The files that ended the program are closed too.
        unmount("flush");
    });
}

/// A file whose writes return the errors of a list.
struct FailingFile {
    errors: &'static [Result],
    writes: Arc<AtomicU32>,
}

impl File for FailingFile {
    fn do_read(&self, _: i64, _: &mut [u8], _: ReadOption) -> Result<usize> {
        Ok(0)
    }

    fn do_write(&self, _: i64, _: &[u8], _: WriteOption) -> Result {
        self.errors[self.writes.fetch_add(1, Ordering::Relaxed) as usize]
    }

    fn do_flush(&self) -> Result {
        Ok(())
    }

    fn do_set_size(&self, _: i64) -> Result {
        Ok(())
    }

    fn do_size(&self) -> Result<i64> {
        Ok(5)
    }

    fn do_operate_range(&self, _: &mut [u8], _: OperationId, _: i64, _: i64, _: &[u8]) -> Result {
        Ok(())
    }
}

fn failing(errors: &'static [Result]) -> (FileHandle, Arc<AtomicU32>) {
    let writes = Arc::new(AtomicU32::new(0));
    let file = FailingFile {
        errors,
        writes: writes.clone(),
    };
    (FileHandle::from_file(Box::new(file), OpenMode::ALL), writes)
}

#[test]
fn a_file_remembers_the_error_of_a_write() {
    run(|| {
        let error = fs::SD_CARD_NOT_PRESENT;
        let (file, writes) = failing(&[Ok(()), Err(fs::SD_CARD_NOT_PRESENT), Ok(())]);
        let write = || file.write(0, b"a", WriteOption::empty());
        assert_eq!(write(), Ok(()));
        assert_eq!(write(), Err(error));
        assert_eq!(write(), Err(error));
        assert_eq!(writes.load(Ordering::Relaxed), 2);

        let mut buffer = [0; 1];
        let read = file.read(0, &mut buffer, ReadOption::empty());
        assert_eq!(read, Err(error));
        assert_eq!(file.flush(), Err(error));
        assert_eq!(file.set_size(1), Err(error));
        assert_eq!(file.size(), Err(error));
        assert_eq!(file.invalidate(0, 1), Ok(()));
        // It closes although nothing was flushed.
        drop(file);
    });
}

#[test]
fn a_file_goes_on_after_there_was_no_space() {
    run(|| {
        const NO_SPACE: Result = Err(fs::NOT_ENOUGH_FREE_SPACE_BIS_USER);
        let (file, _) = failing(&[NO_SPACE, Ok(())]);
        let write = || file.write(0, b"a", WriteOption::empty());
        assert_eq!(write(), NO_SPACE);
        assert_eq!(file.size(), Ok(5));
        assert_eq!(write(), Ok(()));
        assert_aborts(fs::NEED_FLUSH, || drop(file));

        let (file, _) = failing(&[Ok(()), NO_SPACE]);
        let write = || file.write(0, b"a", WriteOption::empty());
        assert_eq!(write(), Ok(()));
        assert_eq!(write(), NO_SPACE);
        drop(file);
    });
}

#[test]
fn reads_can_need_all_bytes() {
    run(|| {
        mount("exact");
        create("exact:/a");
        let file = open_file("exact:/a", OpenMode::ALL).unwrap();
        file.write(0, b"abc", WriteOption::FLUSH).unwrap();
        let mut buffer = [0; 2];
        assert_eq!(file.read(2, &mut buffer, ReadOption::empty()), Ok(1));
        assert_eq!(file.read_exact(2, &mut buffer), Err(fs::OUT_OF_RANGE));
        file.read_exact(1, &mut buffer).unwrap();
        assert_eq!(&buffer, b"bc");

        let storage = FileStorage::new(file);
        storage.write(1, b"x").unwrap();
        storage.flush().unwrap();
        storage.read(0, &mut buffer).unwrap();
        assert_eq!(&buffer, b"ax");
        drop(storage);
        unmount("exact");
    });
}

#[test]
fn services_get_common_paths() {
    run(|| {
        let common_name: CommonMountName = Box::new("@User:");
        register("common", Box::new(Tree::new()), Some(common_name)).unwrap();
        mount("private");

        let mut path = [0xFF; 12];
        assert_eq!(convert_to_fs_common_path(&mut path, "common:/a/b"), Ok(10));
        assert_eq!(&path, b"@User:/a/b\0\0");
        assert_eq!(convert_to_fs_common_path(&mut path, "common:/a/bc"), Ok(11));
        for path_of_program in ["common:/a/bcd", "common:/a/very/long/path"] {
            assert_eq!(
                convert_to_fs_common_path(&mut path, path_of_program),
                Err(fs::TOO_LONG_PATH)
            );
        }
        assert_eq!(
            convert_to_fs_common_path(&mut [], "common:/a"),
            Err(fs::TOO_LONG_PATH)
        );
        assert_eq!(
            convert_to_fs_common_path(&mut path, "private:/a"),
            Err(fs::PRECONDITION_VIOLATION.into())
        );
        assert_eq!(
            convert_to_fs_common_path(&mut path, "nothing:/a"),
            Err(fs::NOT_MOUNTED)
        );
        unmount("common");
        unmount("private");
    });
}

#[test]
fn a_mounted_file_system_is_an_object() {
    run(|| {
        assert_eq!(
            MountedFileSystem::new("object").unwrap_err(),
            fs::NOT_MOUNTED
        );
        mount("object");
        let file_system = MountedFileSystem::new("object").unwrap();
        let path = Path::from_static("/a");
        file_system
            .create_file(path, 4, CreateOption::empty())
            .unwrap();
        let file = file_system.open_file(path, OpenMode::ALL).unwrap();
        assert_eq!(file.size(), Ok(4));
        file.write(0, b"ab", WriteOption::empty()).unwrap();
        assert_aborts(fs::WRITE_MODE_FILE_NOT_CLOSED, || file_system.commit());
        assert_aborts(fs::NEED_FLUSH, || drop(file));

        let mode = OpenDirectoryMode::ALL;
        let root = Path::from_static("/");
        let directory = file_system.open_directory(root, mode).unwrap();
        assert_eq!(directory.entry_count(), Ok(1));
        drop(directory);
        file_system
            .rename_file(path, Path::from_static("/b"))
            .unwrap();
        assert_eq!(entry_type("object:/b"), Ok(DirectoryEntryType::FILE));
        file_system.commit().unwrap();

        // It does not keep the file system, but finds the next one with the name.
        unmount("object");
        assert_eq!(file_system.entry_type(root), Err(fs::NOT_MOUNTED));
        mount("object");
        assert_eq!(file_system.entry_type(path), Err(fs::PATH_NOT_FOUND));
        unmount("object");
    });
}

#[test]
fn directories_above_a_path_are_created() {
    run(|| {
        mount("ensure");
        ensure_directory("ensure:/a/b/c").unwrap();
        ensure_directory("ensure:/a/b/c").unwrap();
        assert_eq!(has_directory("ensure:/a/b/c"), Ok(true));
        assert_eq!(has_file("ensure:/a/b/c"), Ok(false));

        ensure_parent_directory("ensure:/a/d/file").unwrap();
        assert_eq!(has_directory("ensure:/a/d"), Ok(true));
        assert_eq!(has_directory("ensure:/a/d/file"), Ok(false));
        assert_eq!(
            ensure_parent_directory("ensure:/"),
            Err(fs::NOT_IMPLEMENTED)
        );

        create("ensure:/a/d/file");
        assert_eq!(has_file("ensure:/a/d/file"), Ok(true));
        assert_eq!(has_directory("ensure:/a/d/file"), Ok(false));
        assert_eq!(ensure_directory("ensure:/a/d/file"), Ok(()));
        assert_eq!(
            ensure_directory("ensure:/a/d/file/below"),
            Err(fs::PATH_ALREADY_EXISTS)
        );

        assert_eq!(has_file("ensure:a"), Err(fs::INVALID_PATH_FORMAT));
        unmount("ensure");
        assert_eq!(has_file("ensure:/a"), Err(fs::NOT_MOUNTED));
    });
}
