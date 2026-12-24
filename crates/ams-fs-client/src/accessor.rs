// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! File systems, files and directories with what this program does with them.

use alloc::boxed::Box;
use alloc::sync::Arc;
use core::fmt;
use core::sync::atomic::{AtomicBool, Ordering::Relaxed};

use ams_fs::path::{ENTRY_NAME_LENGTH_MAX, HOST_ROOT_FILE_SYSTEM_MOUNT_NAME};
use ams_fs::{File, FileSystem, OpenMode, Path, PathBuf, PathFlags};
use ams_os::{Mutex, abort_with, expect_success};
use ams_results::{Error, Result, fs};

use crate::mount_name::{CommonMountName, MountName};

/// How many files and directories are open.
#[derive(Default)]
struct OpenCounts {
    files: usize,
    files_for_writing: usize,
    directories: usize,
}

/// A mounted file system.
pub(crate) struct FileSystemAccessor {
    name: MountName,
    file_system: Box<dyn FileSystem>,
    common_name: Option<CommonMountName>,
    path_flags: PathFlags,
    open_counts: Mutex<OpenCounts>,
    is_access_log_enabled: AtomicBool,
}

impl FileSystemAccessor {
    /// Ends the program if the name is empty or too long.
    pub fn new(
        name: &str,
        file_system: Box<dyn FileSystem>,
        common_name: Option<CommonMountName>,
    ) -> Self {
        let name = expect_success(MountName::new(name));
        let path_flags = match name.as_bytes() == HOST_ROOT_FILE_SYSTEM_MOUNT_NAME.as_bytes() {
            true => PathFlags::WINDOWS_PATH,
            false => PathFlags::empty(),
        };
        Self {
            name,
            file_system,
            common_name,
            path_flags,
            open_counts: Mutex::new(OpenCounts::default()),
            is_access_log_enabled: AtomicBool::new(false),
        }
    }

    pub fn name(&self) -> &MountName {
        &self.name
    }

    #[doc(alias = "GetCommonMountName")]
    pub fn common_name(&self) -> Result<&CommonMountName> {
        let name = self.common_name.as_ref();
        name.ok_or(fs::PRECONDITION_VIOLATION.into())
    }

    pub fn is_access_log_enabled(&self) -> bool {
        self.is_access_log_enabled.load(Relaxed)
    }

    pub fn enable_access_log(&self) {
        self.is_access_log_enabled.store(true, Relaxed);
    }

    /// Calls `function` with the file system and the normalized path.
    #[doc(alias = "SetUpPath")]
    pub fn with_path<T>(
        &self,
        path: &[u8],
        function: impl FnOnce(&dyn FileSystem, Path<'_>) -> Result<T>,
    ) -> Result<T> {
        let buffer;
        let path = match Path::normalized(path, self.path_flags) {
            Ok(Some(path)) => path,
            _ => {
                buffer = match self.path_flags.contains(PathFlags::WINDOWS_PATH) {
                    true => PathBuf::with_replaced_slashes(path, self.path_flags)?,
                    false => PathBuf::with_replaced_backslashes(path, self.path_flags)?,
                };
                buffer.as_path()
            }
        };
        if path.len() > ENTRY_NAME_LENGTH_MAX {
            return Err(fs::TOO_LONG_PATH);
        }
        function(&*self.file_system, path)
    }

    /// Ends the program if a file is still open for writing.
    pub fn commit(&self) -> Result {
        if self.open_counts.lock().files_for_writing > 0 {
            abort_with(fs::WRITE_MODE_FILE_NOT_CLOSED);
        }
        self.file_system.commit()
    }

    /// Ends the program if something is still open.
    pub fn check_all_closed(&self) {
        let counts = self.open_counts.lock();
        if counts.files > 0 {
            abort_with(fs::FILE_NOT_CLOSED);
        }
        if counts.directories > 0 {
            abort_with(fs::DIRECTORY_NOT_CLOSED);
        }
    }
}

impl fmt::Debug for FileSystemAccessor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileSystemAccessor")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// Counts an open file or directory of a mounted file system.
#[derive(Debug)]
pub(crate) struct OpenEntry {
    accessor: Arc<FileSystemAccessor>,
    /// What a file is open for. Directories have nothing here.
    mode: Option<OpenMode>,
}

impl OpenEntry {
    pub fn new(accessor: Arc<FileSystemAccessor>, mode: Option<OpenMode>) -> Self {
        let entry = Self { accessor, mode };
        entry.change(|count| *count += 1);
        entry
    }

    pub fn is_access_log_enabled(&self) -> bool {
        self.accessor.is_access_log_enabled()
    }

    fn change(&self, change: impl Fn(&mut usize)) {
        let mut counts = self.accessor.open_counts.lock();
        match self.mode {
            Some(mode) => {
                change(&mut counts.files);
                if mode.contains(OpenMode::WRITE) {
                    change(&mut counts.files_for_writing);
                }
            }
            None => change(&mut counts.directories),
        }
    }
}

impl Drop for OpenEntry {
    fn drop(&mut self) {
        self.change(|count| *count -= 1);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WriteState {
    None,
    NeedsFlush,
    Failed,
}

/// What happened with the writes to a file.
#[derive(Debug)]
struct Writes {
    state: WriteState,
    /// The error that all other functions return after it happened once.
    error: Option<Error>,
}

/// An open file that remembers whether its writes worked.
pub(crate) struct FileAccessor {
    file: Box<dyn File>,
    writes: Mutex<Writes>,
}

impl FileAccessor {
    pub const fn new(file: Box<dyn File>) -> Self {
        Self {
            file,
            writes: Mutex::new(Writes {
                state: WriteState::None,
                error: None,
            }),
        }
    }

    /// Returns the file, or the error of an earlier write.
    pub fn file(&self) -> Result<&dyn File> {
        match self.writes.lock().error {
            Some(error) => Err(error),
            None => Ok(&*self.file),
        }
    }

    /// Returns the file even after a write failed.
    pub fn file_after_error(&self) -> &dyn File {
        &*self.file
    }

    /// Changes the file and remembers an error. `next` turns the last state into the new one.
    #[doc(alias = "UpdateLastResult")]
    fn change(
        &self,
        change: impl FnOnce(&dyn File) -> Result,
        next: impl FnOnce(WriteState) -> WriteState,
    ) -> Result {
        let result = change(self.file()?);
        let mut writes = self.writes.lock();
        writes.state = match result {
            Ok(()) => next(writes.state),
            Err(_) => WriteState::Failed,
        };
        if let Err(error) = result {
            // The program can delete something and try again.
            if !fs::NOT_ENOUGH_FREE_SPACE.contains(error) {
                writes.error = Some(error);
            }
        }
        result
    }

    pub fn write(&self, is_flushed: bool, write: impl FnOnce(&dyn File) -> Result) -> Result {
        self.change(write, |_| match is_flushed {
            true => WriteState::None,
            false => WriteState::NeedsFlush,
        })
    }

    pub fn flush(&self) -> Result {
        self.change(|file| file.flush(), |_| WriteState::None)
    }

    pub fn set_size(&self, size: i64) -> Result {
        self.change(|file| file.set_size(size), |state| state)
    }

    /// Ends the program if there are writes that nobody flushed.
    pub fn check_flushed(&self) {
        let writes = self.writes.lock();
        if writes.error.is_none() && writes.state == WriteState::NeedsFlush {
            abort_with(fs::NEED_FLUSH);
        }
    }
}
