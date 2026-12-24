// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::boxed::Box;
use alloc::sync::Arc;
use core::fmt;

use ams_fs::{
    CreateOption, Directory, DirectoryEntryType, File, FileSystem, OpenDirectoryMode, OpenMode,
    OperationId, Path, PathBuf, ReadOption, WriteOption, try_box,
};
use ams_fssystem::PooledBuffer;
use ams_os::Mutex;
use ams_results::{Result, fs};
use ams_sf::ObjectId;

use crate::{copy_directory_recursively, retry_finitely_for_target_locked};

#[doc(alias = "IdealWorkBufferSize")]
const IDEAL_BUFFER_SIZE: usize = 0x10_0000;
#[doc(alias = "MinimumWorkBufferSize")]
const MIN_BUFFER_SIZE: usize = 0x400;

#[doc(alias = "CommittedDirectoryPath")]
const COMMITTED: Path<'_> = Path::from_static("/0");
#[doc(alias = "WorkingDirectoryPath")]
const WORKING: Path<'_> = Path::from_static("/1");
#[doc(alias = "SynchronizingDirectoryPath")]
const SYNCHRONIZING: Path<'_> = Path::from_static("/_");
#[doc(alias = "LockFilePath")]
const LOCK_FILE: Path<'_> = Path::from_static("/.lock");

/// What a [`DirectorySaveDataFileSystem`] can do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SaveDataOptions {
    /// There is a copy with the state of the last commit.
    pub is_journaling_supported: bool,
    /// Several file systems can be committed together.
    pub is_multi_commit_supported: bool,
    /// Changes are only in the working copy until a commit. Without this, but with support for it,
    /// all accesses go to the committed copy.
    pub is_journaling_enabled: bool,
}

/// Save data in the directories of another file system.
///
/// `/1` has the files that the program works on and `/0` those of the last commit. A commit copies
/// `/1` to `/_` and gives that the name `/0`. If the power goes off in between, there is no `/0`,
/// and the next start finishes the commit.
pub struct DirectorySaveDataFileSystem<F> {
    base: F,
    options: SaveDataOptions,
    /// The number of open files that can be written. All accesses hold the lock.
    #[doc(alias("m_accessor_mutex", "m_open_writable_files"))]
    writable_file_count: Arc<Mutex<usize>>,
    /// Keeps others away from the same save data.
    _lock_file: Box<dyn File>,
}

impl<F: FileSystem> DirectorySaveDataFileSystem<F> {
    /// Opens save data. This finishes a commit that was interrupted, creates the directories if
    /// they are missing and discards changes without a commit.
    #[doc(alias = "Initialize")]
    pub fn new(base: F, options: SaveDataOptions) -> Result<Self> {
        let lock_file = open_lock_file(&base)?;
        let file_system = Self {
            base,
            options,
            writable_file_count: Arc::new(Mutex::new(0)),
            _lock_file: lock_file,
        };
        file_system.initialize()?;
        Ok(file_system)
    }

    fn initialize(&self) -> Result {
        if !self.exists(WORKING)? {
            self.base.create_directory(WORKING)?;
            // Upstream creates this one without a check. It then fails once if the power went off
            // while the working directory was made again.
            if self.options.is_journaling_supported && !self.exists(COMMITTED)? {
                self.base.create_directory(COMMITTED)?;
            }
        }
        if !self.options.is_journaling_supported {
            return Ok(());
        }

        if !self.exists(COMMITTED)? {
            self.synchronize(SYNCHRONIZING, WORKING)?;
            return self.base.rename_directory(SYNCHRONIZING, COMMITTED);
        }
        if self.options.is_journaling_enabled {
            self.synchronize(WORKING, COMMITTED)?;
        }
        Ok(())
    }

    fn exists(&self, path: Path<'_>) -> Result<bool> {
        match self.base.entry_type(path) {
            Ok(_) => Ok(true),
            Err(error) if error.code() == fs::PATH_NOT_FOUND => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Makes one directory a copy of the other.
    #[doc(alias = "SynchronizeDirectory")]
    fn synchronize(&self, destination: Path<'_>, source: Path<'_>) -> Result {
        match self.base.delete_directory_recursively(destination) {
            Err(error) if error.code() != fs::PATH_NOT_FOUND => return Err(error),
            _ => {}
        }
        self.base.create_directory(destination)?;

        let mut buffer = PooledBuffer::new_large(IDEAL_BUFFER_SIZE, MIN_BUFFER_SIZE);
        copy_directory_recursively(&self.base, &self.base, destination, source, &mut buffer)
    }

    #[doc(alias = "ResolvePath")]
    fn resolve(&self, path: Path<'_>) -> Result<PathBuf> {
        let options = &self.options;
        if options.is_journaling_supported && !options.is_journaling_enabled {
            COMMITTED.join(path)
        } else {
            WORKING.join(path)
        }
    }
}

impl<F: fmt::Debug> fmt::Debug for DirectorySaveDataFileSystem<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DirectorySaveDataFileSystem")
            .field("base", &self.base)
            .field("options", &self.options)
            .finish_non_exhaustive()
    }
}

#[doc(alias = "AcquireLockFile")]
fn open_lock_file<F: FileSystem>(base: &F) -> Result<Box<dyn File>> {
    match base.open_file(LOCK_FILE, OpenMode::READ_WRITE) {
        Err(error) if error.code() == fs::PATH_NOT_FOUND => {
            base.create_file(LOCK_FILE, 0, CreateOption::empty())?;
            base.open_file(LOCK_FILE, OpenMode::READ_WRITE)
        }
        result => result,
    }
}

struct DirectorySaveDataFile {
    base: Box<dyn File>,
    /// Is only there to be dropped, after the file.
    _writable: Option<WritableFile>,
}

/// Counts as an open file that can be written.
struct WritableFile(Arc<Mutex<usize>>);

impl Drop for WritableFile {
    #[doc(alias = "DecrementWriteOpenFileCount")]
    fn drop(&mut self) {
        *self.0.lock() -= 1;
    }
}

impl File for DirectorySaveDataFile {
    fn object_id(&self) -> Option<ObjectId> {
        self.base.object_id()
    }

    fn do_read(&self, offset: i64, buffer: &mut [u8], option: ReadOption) -> Result<usize> {
        self.base.read(offset, buffer, option)
    }

    fn do_write(&self, offset: i64, buffer: &[u8], option: WriteOption) -> Result {
        self.base.write(offset, buffer, option)
    }

    fn do_flush(&self) -> Result {
        self.base.flush()
    }

    fn do_set_size(&self, size: i64) -> Result {
        self.base.set_size(size)
    }

    fn do_size(&self) -> Result<i64> {
        self.base.size()
    }

    fn do_operate_range(
        &self,
        output: &mut [u8],
        operation: OperationId,
        offset: i64,
        size: i64,
        input: &[u8],
    ) -> Result {
        self.base
            .operate_range(output, operation, offset, size, input)
    }
}

impl<F: FileSystem> FileSystem for DirectorySaveDataFileSystem<F> {
    fn do_create_file(&self, path: Path<'_>, size: i64, option: CreateOption) -> Result {
        let path = self.resolve(path)?;
        let _guard = self.writable_file_count.lock();
        self.base.create_file(path.as_path(), size, option)
    }

    fn do_delete_file(&self, path: Path<'_>) -> Result {
        let path = self.resolve(path)?;
        let _guard = self.writable_file_count.lock();
        self.base.delete_file(path.as_path())
    }

    fn do_create_directory(&self, path: Path<'_>) -> Result {
        let path = self.resolve(path)?;
        let _guard = self.writable_file_count.lock();
        self.base.create_directory(path.as_path())
    }

    fn do_delete_directory(&self, path: Path<'_>) -> Result {
        let path = self.resolve(path)?;
        let _guard = self.writable_file_count.lock();
        self.base.delete_directory(path.as_path())
    }

    fn do_delete_directory_recursively(&self, path: Path<'_>) -> Result {
        let path = self.resolve(path)?;
        let _guard = self.writable_file_count.lock();
        self.base.delete_directory_recursively(path.as_path())
    }

    fn do_rename_file(&self, old_path: Path<'_>, new_path: Path<'_>) -> Result {
        let (old_path, new_path) = (self.resolve(old_path)?, self.resolve(new_path)?);
        let _guard = self.writable_file_count.lock();
        self.base
            .rename_file(old_path.as_path(), new_path.as_path())
    }

    fn do_rename_directory(&self, old_path: Path<'_>, new_path: Path<'_>) -> Result {
        let (old_path, new_path) = (self.resolve(old_path)?, self.resolve(new_path)?);
        let _guard = self.writable_file_count.lock();
        self.base
            .rename_directory(old_path.as_path(), new_path.as_path())
    }

    fn do_entry_type(&self, path: Path<'_>) -> Result<DirectoryEntryType> {
        let path = self.resolve(path)?;
        let _guard = self.writable_file_count.lock();
        self.base.entry_type(path.as_path())
    }

    fn do_open_file(&self, path: Path<'_>, mode: OpenMode) -> Result<Box<dyn File>> {
        let path = self.resolve(path)?;
        let mut writable_file_count = self.writable_file_count.lock();
        let mut file = try_box(
            DirectorySaveDataFile {
                base: self.base.open_file(path.as_path(), mode)?,
                _writable: None,
            },
            fs::ALLOCATION_MEMORY_FAILED_IN_DIRECTORY_SAVE_DATA_FILE_SYSTEM_A,
        )?;
        if mode.contains(OpenMode::WRITE) {
            *writable_file_count += 1;
            file._writable = Some(WritableFile(self.writable_file_count.clone()));
        }
        Ok(file)
    }

    fn do_open_directory(
        &self,
        path: Path<'_>,
        mode: OpenDirectoryMode,
    ) -> Result<Box<dyn Directory>> {
        let path = self.resolve(path)?;
        let _guard = self.writable_file_count.lock();
        self.base.open_directory(path.as_path(), mode)
    }

    fn do_commit(&self) -> Result {
        let writable_file_count = self.writable_file_count.lock();
        if !self.options.is_journaling_enabled || !self.options.is_journaling_supported {
            return Ok(());
        }
        if *writable_file_count != 0 {
            return Err(fs::WRITE_MODE_FILE_NOT_CLOSED);
        }

        let rename =
            |from, to| retry_finitely_for_target_locked(|| self.base.rename_directory(from, to));
        rename(COMMITTED, SYNCHRONIZING)?;
        retry_finitely_for_target_locked(|| self.synchronize(SYNCHRONIZING, WORKING))?;
        rename(SYNCHRONIZING, COMMITTED)
    }

    fn do_free_space_size(&self, _path: Path<'_>) -> Result<i64> {
        let _guard = self.writable_file_count.lock();
        self.base.free_space_size(WORKING)
    }

    fn do_total_space_size(&self, _path: Path<'_>) -> Result<i64> {
        let _guard = self.writable_file_count.lock();
        self.base.total_space_size(WORKING)
    }

    fn do_clean_directory_recursively(&self, path: Path<'_>) -> Result {
        let path = self.resolve(path)?;
        let _guard = self.writable_file_count.lock();
        self.base.clean_directory_recursively(path.as_path())
    }

    fn do_commit_provisionally(&self, _counter: i64) -> Result {
        if !self.options.is_multi_commit_supported {
            return Err(fs::UNSUPPORTED_COMMIT_PROVISIONALLY_FOR_DIRECTORY_SAVE_DATA_FILE_SYSTEM);
        }
        Ok(())
    }

    fn do_rollback(&self) -> Result {
        // Without a journal there is nothing to go back to.
        if !self.options.is_journaling_supported {
            return Ok(());
        }
        let _guard = self.writable_file_count.lock();
        self.initialize()
    }
}
