// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Files and directories of mounted file systems.
//!
//! Paths start with the name of the file system, like `sdmc:/directory/file`. They can have any
//! bytes. A zero ends them.

use alloc::boxed::Box;
use alloc::sync::Arc;
use core::fmt::{self, Write};

use ams_fs::{
    CreateOption, Directory, DirectoryEntry, DirectoryEntryType, File, FileSystem, FileTimeStamp,
    OpenDirectoryMode, OpenMode, OperationId, Path, QueryId, ReadOption, WriteOption, try_box,
};
use ams_results::{Result, fs};
use ams_svc::Tick;

use crate::access_log::{self, Call, IdName, Target, Text, no_details, number_or_zero};
use crate::accessor::{FileAccessor, FileSystemAccessor, OpenEntry};
use crate::context::check;
use crate::mount_name::{MountName, until_zero};
use crate::mount_table::{find, find_with_path};

/// A path of a mounted file system.
#[derive(Clone, Copy)]
enum MountedPath<'a> {
    /// The name and the path as the program wrote them.
    Whole(&'a [u8]),
    Parts(&'a MountName, Path<'a>),
}

impl<'a> MountedPath<'a> {
    fn new(path: &'a (impl AsRef<[u8]> + ?Sized)) -> Self {
        Self::Whole(until_zero(path.as_ref()))
    }

    fn find(self) -> Result<(Arc<FileSystemAccessor>, &'a [u8])> {
        match self {
            Self::Whole(path) => find_with_path(path),
            Self::Parts(name, path) => Ok((find(name.as_bytes())?, path.as_bytes())),
        }
    }

    fn write(self, name: &str, text: &mut Text) -> fmt::Result {
        match self {
            Self::Whole(path) => text.quoted(name, path),
            Self::Parts(mount_name, path) => {
                write!(text, ", {name}: \"")?;
                text.push(mount_name.as_bytes())?;
                text.push(b":")?;
                text.push(path.as_bytes())?;
                text.push(b"\"")
            }
        }
    }
}

/// Finds the file system of a path. Only an error gets into the log.
fn find_for<'a>(
    function: &'static str,
    path: MountedPath<'a>,
    details: impl FnOnce(&mut Text) -> fmt::Result,
) -> Result<(Arc<FileSystemAccessor>, &'a [u8])> {
    let call = Call::new(function, access_log::is_enabled(Target::ALL));
    check(call.run_and_log_error(|| path.find(), details))
}

/// Returns the call of a function with a file system. The log can be off for single file systems.
#[doc(alias = "AMS_FS_IMPL_ACCESS_LOG_FILESYSTEM")]
fn call_on(function: &'static str, accessor: &FileSystemAccessor) -> Call {
    let is_enabled = access_log::is_enabled(Target::ALL) && accessor.is_access_log_enabled();
    Call::new(function, is_enabled)
}

/// Calls a function of the file system with a path.
fn on_path<T>(
    function: &'static str,
    path: MountedPath<'_>,
    operation: impl FnOnce(&dyn FileSystem, Path<'_>) -> Result<T>,
    details: impl FnOnce(&mut Text, Option<&T>) -> fmt::Result,
) -> Result<T> {
    let (accessor, sub_path) = find_for(function, path, |text| path.write("path", text))?;
    check(call_on(function, &accessor).run(
        || accessor.with_path(sub_path, operation),
        |text, value| {
            path.write("path", text)?;
            details(text, value)
        },
    ))
}

fn create_file_at(path: MountedPath<'_>, size: i64, option: CreateOption) -> Result {
    on_path(
        "CreateFile",
        path,
        |file_system, path| file_system.create_file(path, size, option),
        |text, _| write!(text, ", size: {size}"),
    )
}

fn delete_file_at(path: MountedPath<'_>) -> Result {
    on_path(
        "DeleteFile",
        path,
        |fs, path| fs.delete_file(path),
        no_details,
    )
}

fn create_directory_at(path: MountedPath<'_>) -> Result {
    on_path(
        "CreateDirectory",
        path,
        |file_system, path| file_system.create_directory(path),
        no_details,
    )
}

fn delete_directory_at(path: MountedPath<'_>) -> Result {
    on_path(
        "DeleteDirectory",
        path,
        |file_system, path| file_system.delete_directory(path),
        no_details,
    )
}

fn delete_directory_recursively_at(path: MountedPath<'_>) -> Result {
    on_path(
        "DeleteDirectoryRecursively",
        path,
        |file_system, path| file_system.delete_directory_recursively(path),
        no_details,
    )
}

fn clean_directory_recursively_at(path: MountedPath<'_>) -> Result {
    on_path(
        "CleanDirectoryRecursively",
        path,
        |file_system, path| file_system.clean_directory_recursively(path),
        no_details,
    )
}

fn rename_at(
    function: &'static str,
    old_path: MountedPath<'_>,
    new_path: MountedPath<'_>,
    rename: impl FnOnce(&dyn FileSystem, Path<'_>, Path<'_>) -> Result,
) -> Result {
    let write_paths = |text: &mut Text| {
        old_path.write("path", text)?;
        new_path.write("new_path", text)
    };
    let (accessor, old_sub_path) = find_for(function, old_path, write_paths)?;
    let (new_accessor, new_sub_path) = find_for(function, new_path, write_paths)?;
    check(call_on(function, &accessor).run(
        || {
            if !Arc::ptr_eq(&accessor, &new_accessor) {
                return Err(fs::RENAME_TO_OTHER_FILE_SYSTEM);
            }
            accessor.with_path(old_sub_path, |file_system, old_path| {
                accessor.with_path(new_sub_path, |_, new_path| {
                    rename(file_system, old_path, new_path)
                })
            })
        },
        |text, _| write_paths(text),
    ))
}

fn rename_file_at(old_path: MountedPath<'_>, new_path: MountedPath<'_>) -> Result {
    rename_at(
        "RenameFile",
        old_path,
        new_path,
        |fs, old_path, new_path| fs.rename_file(old_path, new_path),
    )
}

fn rename_directory_at(old_path: MountedPath<'_>, new_path: MountedPath<'_>) -> Result {
    rename_at(
        "RenameDirectory",
        old_path,
        new_path,
        |fs, old_path, new_path| fs.rename_directory(old_path, new_path),
    )
}

fn entry_type_at(path: MountedPath<'_>) -> Result<DirectoryEntryType> {
    on_path(
        "GetEntryType",
        path,
        |file_system, path| file_system.entry_type(path),
        |text, value| {
            let entry_type = value.copied().unwrap_or(DirectoryEntryType::DIRECTORY);
            write!(text, ", entry_type: {}", IdName::from(entry_type))
        },
    )
}

fn open_file_at(path: MountedPath<'_>, mode: OpenMode) -> Result<FileHandle> {
    const FUNCTION: &str = "OpenFile";
    let details = |text: &mut Text| {
        path.write("path", text)?;
        write!(text, ", open_mode: {:#X}", mode.bits())
    };
    let (accessor, sub_path) = find_for(FUNCTION, path, details)?;
    let open = || {
        let file = accessor.with_path(sub_path, |fs, path| fs.open_file(path, mode))?;
        let entry = OpenEntry::new(accessor.clone(), Some(mode));
        Ok(FileHandle::new(file, mode, Some(entry)))
    };
    check(call_on(FUNCTION, &accessor).run(open, |text, _| details(text)))
}

fn open_directory_at(path: MountedPath<'_>, mode: OpenDirectoryMode) -> Result<DirectoryHandle> {
    const FUNCTION: &str = "OpenDirectory";
    let details = |text: &mut Text| {
        path.write("path", text)?;
        write!(text, ", open_mode: {:#X}", mode.bits())
    };
    let (accessor, sub_path) = find_for(FUNCTION, path, details)?;
    let open = || {
        let directory = accessor.with_path(sub_path, |fs, path| fs.open_directory(path, mode))?;
        Ok(DirectoryHandle {
            directory,
            entry: OpenEntry::new(accessor.clone(), None),
            close: None,
        })
    };
    check(call_on(FUNCTION, &accessor).run(open, |text, _| details(text)))
}

/// Calls a function that never gets into the log.
fn on_path_without_log<T>(
    path: MountedPath<'_>,
    operation: impl FnOnce(&dyn FileSystem, Path<'_>) -> Result<T>,
) -> Result<T> {
    let (accessor, sub_path) = check(path.find())?;
    check(accessor.with_path(sub_path, operation))
}

fn commit_with_name(function: &'static str, name: &[u8]) -> Result {
    let details = |text: &mut Text| text.quoted("name", name);
    let call = Call::new(function, access_log::is_enabled(Target::ALL));
    let accessor = check(call.run_and_log_error(|| find(name), details))?;
    check(call_on(function, &accessor).run(|| accessor.commit(), |text, _| details(text)))
}

pub fn create_file(path: impl AsRef<[u8]>, size: i64, option: CreateOption) -> Result {
    create_file_at(MountedPath::new(&path), size, option)
}

pub fn delete_file(path: impl AsRef<[u8]>) -> Result {
    delete_file_at(MountedPath::new(&path))
}

pub fn create_directory(path: impl AsRef<[u8]>) -> Result {
    create_directory_at(MountedPath::new(&path))
}

/// Deletes an empty directory.
pub fn delete_directory(path: impl AsRef<[u8]>) -> Result {
    delete_directory_at(MountedPath::new(&path))
}

pub fn delete_directory_recursively(path: impl AsRef<[u8]>) -> Result {
    delete_directory_recursively_at(MountedPath::new(&path))
}

/// Deletes everything in a directory.
pub fn clean_directory_recursively(path: impl AsRef<[u8]>) -> Result {
    clean_directory_recursively_at(MountedPath::new(&path))
}

/// Moves a file. Both paths must be in the same file system.
pub fn rename_file(old_path: impl AsRef<[u8]>, new_path: impl AsRef<[u8]>) -> Result {
    rename_file_at(MountedPath::new(&old_path), MountedPath::new(&new_path))
}

/// Moves a directory. Both paths must be in the same file system.
pub fn rename_directory(old_path: impl AsRef<[u8]>, new_path: impl AsRef<[u8]>) -> Result {
    rename_directory_at(MountedPath::new(&old_path), MountedPath::new(&new_path))
}

#[doc(alias = "GetEntryType")]
pub fn entry_type(path: impl AsRef<[u8]>) -> Result<DirectoryEntryType> {
    entry_type_at(MountedPath::new(&path))
}

pub fn open_file(path: impl AsRef<[u8]>, mode: OpenMode) -> Result<FileHandle> {
    open_file_at(MountedPath::new(&path), mode)
}

pub fn open_directory(path: impl AsRef<[u8]>, mode: OpenDirectoryMode) -> Result<DirectoryHandle> {
    open_directory_at(MountedPath::new(&path), mode)
}

#[doc(alias = "GetFreeSpaceSize")]
pub fn free_space_size(path: impl AsRef<[u8]>) -> Result<i64> {
    on_path_without_log(MountedPath::new(&path), |fs, path| fs.free_space_size(path))
}

#[doc(alias = "GetTotalSpaceSize")]
pub fn total_space_size(path: impl AsRef<[u8]>) -> Result<i64> {
    on_path_without_log(MountedPath::new(&path), |fs, path| {
        fs.total_space_size(path)
    })
}

/// Makes a directory look like one large file that has the files in it as parts.
pub fn set_concatenation_file_attribute(path: impl AsRef<[u8]>) -> Result {
    on_path_without_log(MountedPath::new(&path), |file_system, path| {
        file_system.query_entry(
            &mut [],
            &[],
            QueryId::SET_CONCATENATION_FILE_ATTRIBUTE,
            path,
        )
    })
}

#[doc(alias("GetFileTimeStamp", "GetFileTimeStampRawForDebug"))]
pub fn file_time_stamp(path: impl AsRef<[u8]>) -> Result<FileTimeStamp> {
    on_path_without_log(MountedPath::new(&path), |fs, path| fs.file_time_stamp(path))
}

/// Makes all changes of a file system permanent, which save data need.
///
/// Ends the program if a file is still open for writing.
pub fn commit(mount_name: &str) -> Result {
    commit_with_name("Commit", mount_name.as_bytes())
}

/// Does the same as [`commit`] under another name in the log.
pub fn commit_save_data(mount_name: &str) -> Result {
    commit_with_name("CommitSaveData", mount_name.as_bytes())
}

/// Writes a line about a closed file or directory after everything else has been dropped.
struct CloseLog {
    call: Call,
    start: Tick,
}

impl CloseLog {
    fn start(call: Call) -> Option<Self> {
        call.is_enabled().then(|| Self {
            call,
            start: ams_os::system_tick(),
        })
    }
}

impl Drop for CloseLog {
    fn drop(&mut self) {
        self.call.output(self.start, &Ok(()), no_details);
    }
}

fn handle_call(function: &'static str, entry: Option<&OpenEntry>, handle: usize) -> Call {
    let is_enabled =
        access_log::is_enabled(Target::ALL) && entry.is_some_and(OpenEntry::is_access_log_enabled);
    Call::new(function, is_enabled).with_handle(handle)
}

/// An open file of a mounted file system. Its functions are those of [`File`].
///
/// After a write failed, everything but [`operate_range`](File::operate_range) returns the same
/// error, unless there was just no space left. Dropping the value closes the file. That ends the
/// program if the last writes were not flushed.
pub struct FileHandle {
    accessor: FileAccessor,
    mode: OpenMode,
    /// Must drop after the file.
    entry: Option<OpenEntry>,
    /// Must drop last.
    close: Option<CloseLog>,
}

impl FileHandle {
    fn new(file: Box<dyn File>, mode: OpenMode, entry: Option<OpenEntry>) -> Self {
        Self {
            accessor: FileAccessor::new(file),
            mode,
            entry,
            close: None,
        }
    }

    /// Makes a handle for a file that is not from a mounted file system.
    pub fn from_file(file: Box<dyn File>, mode: OpenMode) -> Self {
        Self::new(file, mode, None)
    }

    /// Returns what the file is open for.
    #[doc(alias = "GetFileOpenMode")]
    pub fn open_mode(&self) -> OpenMode {
        let mode = self.mode;
        let _ = self.call("GetFileOpenMode").run(
            || Ok(()),
            |text, _| write!(text, ", open_mode: {:#X}", mode.bits()),
        );
        mode
    }

    fn call(&self, function: &'static str) -> Call {
        let file: *const dyn File = self.accessor.file_after_error();
        handle_call(function, self.entry.as_ref(), file.addr())
    }
}

impl Drop for FileHandle {
    #[doc(alias = "CloseFile")]
    fn drop(&mut self) {
        self.close = CloseLog::start(self.call("CloseFile"));
        self.accessor.check_flushed();
    }
}

impl fmt::Debug for FileHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileHandle")
            .field("mode", &self.mode)
            .finish_non_exhaustive()
    }
}

impl File for FileHandle {
    fn read(&self, offset: i64, buffer: &mut [u8], option: ReadOption) -> Result<usize> {
        let size = buffer.len();
        check(self.call("ReadFile").run(
            || self.accessor.file()?.read(offset, buffer, option),
            |text, count| {
                let count = number_or_zero(count);
                write!(text, ", offset: {offset}, size: {size}, read_size: {count}")
            },
        ))
    }

    fn read_exact(&self, offset: i64, buffer: &mut [u8]) -> Result {
        let count = self.read(offset, buffer, ReadOption::empty())?;
        check(match count == buffer.len() {
            true => Ok(()),
            false => Err(fs::OUT_OF_RANGE),
        })
    }

    fn write(&self, offset: i64, buffer: &[u8], option: WriteOption) -> Result {
        let is_flushed = option.contains(WriteOption::FLUSH);
        check(self.call("WriteFile").run(
            || {
                self.accessor
                    .write(is_flushed, |file| file.write(offset, buffer, option))
            },
            |text, _| {
                write!(text, ", offset: {offset}, size: {}", buffer.len())?;
                match is_flushed {
                    true => text.push(b", write_option: Flush"),
                    false => Ok(()),
                }
            },
        ))
    }

    fn flush(&self) -> Result {
        check(
            self.call("FlushFile")
                .run(|| self.accessor.flush(), no_details),
        )
    }

    fn set_size(&self, size: i64) -> Result {
        check(self.call("SetFileSize").run(
            || self.accessor.set_size(size),
            |text, _| write!(text, ", size: {size}"),
        ))
    }

    fn size(&self) -> Result<i64> {
        check(self.call("GetFileSize").run(
            || self.accessor.file()?.size(),
            |text, size| write!(text, ", size: {}", number_or_zero(size)),
        ))
    }

    fn operate_range(
        &self,
        output: &mut [u8],
        operation: OperationId,
        offset: i64,
        size: i64,
        input: &[u8],
    ) -> Result {
        let file = self.accessor.file_after_error();
        check(file.operate_range(output, operation, offset, size, input))
    }

    fn do_read(&self, offset: i64, buffer: &mut [u8], option: ReadOption) -> Result<usize> {
        self.read(offset, buffer, option)
    }

    fn do_write(&self, offset: i64, buffer: &[u8], option: WriteOption) -> Result {
        self.write(offset, buffer, option)
    }

    fn do_flush(&self) -> Result {
        self.flush()
    }

    fn do_set_size(&self, size: i64) -> Result {
        self.set_size(size)
    }

    fn do_size(&self) -> Result<i64> {
        self.size()
    }

    fn do_operate_range(
        &self,
        output: &mut [u8],
        operation: OperationId,
        offset: i64,
        size: i64,
        input: &[u8],
    ) -> Result {
        self.operate_range(output, operation, offset, size, input)
    }
}

/// An open directory of a mounted file system. Its functions are those of [`Directory`].
///
/// Dropping the value closes the directory.
pub struct DirectoryHandle {
    directory: Box<dyn Directory>,
    /// Must drop after the directory.
    entry: OpenEntry,
    /// Must drop last.
    close: Option<CloseLog>,
}

impl DirectoryHandle {
    fn call(&self, function: &'static str) -> Call {
        let directory: *const dyn Directory = &*self.directory;
        handle_call(function, Some(&self.entry), directory.addr())
    }
}

impl Drop for DirectoryHandle {
    #[doc(alias = "CloseDirectory")]
    fn drop(&mut self) {
        self.close = CloseLog::start(self.call("CloseDirectory"));
    }
}

impl fmt::Debug for DirectoryHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DirectoryHandle").finish_non_exhaustive()
    }
}

impl Directory for DirectoryHandle {
    #[doc(alias = "ReadDirectory")]
    fn read(&self, entries: &mut [DirectoryEntry]) -> Result<usize> {
        let limit = entries.len();
        check(self.call("ReadDirectory").run(
            || self.directory.read(entries),
            |text, count| {
                let count = number_or_zero(count);
                write!(text, ", entry_buffer_count: {limit}, entry_count: {count}")
            },
        ))
    }

    #[doc(alias = "GetDirectoryEntryCount")]
    fn entry_count(&self) -> Result<i64> {
        check(self.call("GetDirectoryEntryCount").run(
            || self.directory.entry_count(),
            |text, count| write!(text, ", entry_count: {}", number_or_zero(count)),
        ))
    }

    fn do_read(&self, entries: &mut [DirectoryEntry]) -> Result<usize> {
        self.read(entries)
    }

    fn do_entry_count(&self) -> Result<i64> {
        self.entry_count()
    }
}

/// A mounted file system as an object, for code that works with any [`FileSystem`].
///
/// It finds the file system by its name every time, so it does not keep anything mounted.
#[derive(Clone, Copy, Debug)]
pub struct MountedFileSystem {
    name: MountName,
}

impl MountedFileSystem {
    /// # Errors
    ///
    /// - [`INVALID_MOUNT_NAME`](fs::INVALID_MOUNT_NAME)
    /// - [`NOT_MOUNTED`](fs::NOT_MOUNTED)
    pub fn new(mount_name: &str) -> Result<Self> {
        let name = MountName::new(mount_name)?;
        find(name.as_bytes())?;
        Ok(Self { name })
    }

    fn path<'a>(&'a self, path: Path<'a>) -> MountedPath<'a> {
        MountedPath::Parts(&self.name, path)
    }
}

impl FileSystem for MountedFileSystem {
    fn do_create_file(&self, path: Path<'_>, size: i64, option: CreateOption) -> Result {
        create_file_at(self.path(path), size, option)
    }

    fn do_delete_file(&self, path: Path<'_>) -> Result {
        delete_file_at(self.path(path))
    }

    fn do_create_directory(&self, path: Path<'_>) -> Result {
        create_directory_at(self.path(path))
    }

    fn do_delete_directory(&self, path: Path<'_>) -> Result {
        delete_directory_at(self.path(path))
    }

    fn do_delete_directory_recursively(&self, path: Path<'_>) -> Result {
        delete_directory_recursively_at(self.path(path))
    }

    fn do_rename_file(&self, old_path: Path<'_>, new_path: Path<'_>) -> Result {
        rename_file_at(self.path(old_path), self.path(new_path))
    }

    fn do_rename_directory(&self, old_path: Path<'_>, new_path: Path<'_>) -> Result {
        rename_directory_at(self.path(old_path), self.path(new_path))
    }

    fn do_entry_type(&self, path: Path<'_>) -> Result<DirectoryEntryType> {
        entry_type_at(self.path(path))
    }

    fn do_open_file(&self, path: Path<'_>, mode: OpenMode) -> Result<Box<dyn File>> {
        let file = open_file_at(self.path(path), mode)?;
        Ok(try_box(file, fs::ALLOCATION_MEMORY_FAILED_NEW)?)
    }

    fn do_open_directory(
        &self,
        path: Path<'_>,
        mode: OpenDirectoryMode,
    ) -> Result<Box<dyn Directory>> {
        let directory = open_directory_at(self.path(path), mode)?;
        Ok(try_box(directory, fs::ALLOCATION_MEMORY_FAILED_NEW)?)
    }

    fn do_commit(&self) -> Result {
        commit_with_name("Commit", self.name.as_bytes())
    }

    fn do_free_space_size(&self, path: Path<'_>) -> Result<i64> {
        on_path_without_log(self.path(path), |fs, path| fs.free_space_size(path))
    }

    fn do_total_space_size(&self, path: Path<'_>) -> Result<i64> {
        on_path_without_log(self.path(path), |fs, path| fs.total_space_size(path))
    }

    fn do_clean_directory_recursively(&self, path: Path<'_>) -> Result {
        clean_directory_recursively_at(self.path(path))
    }

    fn do_file_time_stamp(&self, path: Path<'_>) -> Result<FileTimeStamp> {
        on_path_without_log(self.path(path), |fs, path| fs.file_time_stamp(path))
    }

    fn do_query_entry(
        &self,
        output: &mut [u8],
        input: &[u8],
        query: QueryId,
        path: Path<'_>,
    ) -> Result {
        on_path_without_log(self.path(path), |file_system, path| {
            file_system.query_entry(output, input, query, path)
        })
    }
}
