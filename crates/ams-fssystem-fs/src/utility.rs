// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;

use ams_fs::{
    CreateOption, Directory, DirectoryEntry, DirectoryEntryType, FileSystem, OpenDirectoryMode,
    OpenMode, Path, ReadOption, WriteOption,
};
use ams_os::{Semaphore, thread};
use ams_results::{Result, fs};
use ams_util::TimeSpan;

/// What [`iterate_directory_recursively`] has reached.
#[derive(Clone, Copy, Debug)]
pub enum Visit<'a> {
    /// A directory, before the entries in it.
    EnterDirectory(&'a DirectoryEntry),
    /// A directory, after the entries in it.
    ExitDirectory,
    File(&'a DirectoryEntry),
}

/// Calls `visit` with the path of everything in a directory, but not for the directory itself.
///
/// The first error ends it. An entry without a name is an error too: the root of a damaged image
/// can contain itself, and this would never end.
pub fn iterate_directory_recursively<F: FileSystem + ?Sized>(
    file_system: &F,
    root: Path<'_>,
    mut visit: impl FnMut(Visit<'_>, Path<'_>) -> Result,
) -> Result {
    let mut path = root.to_buf()?;
    let mut entry = DirectoryEntry::default();
    // The directories from the root to the current one. Damaged images can have any depth, so this
    // must not be on the stack.
    let mut open: Vec<Box<dyn Directory>> = Vec::new();
    push(&mut open, file_system, root)?;

    while let Some(directory) = open.last() {
        if directory.read(core::slice::from_mut(&mut entry))? == 0 {
            open.pop();
            if !open.is_empty() {
                visit(Visit::ExitDirectory, path.as_path())?;
                path.remove_child()?;
            }
            continue;
        }

        if entry.name().is_empty() {
            return Err(fs::INVALID_PATH_FORMAT);
        }
        path.append_child(entry.name())?;
        if entry.entry_type() == DirectoryEntryType::DIRECTORY {
            visit(Visit::EnterDirectory(&entry), path.as_path())?;
            push(&mut open, file_system, path.as_path())?;
        } else {
            visit(Visit::File(&entry), path.as_path())?;
            path.remove_child()?;
        }
    }
    Ok(())
}

fn push<F: FileSystem + ?Sized>(
    open: &mut Vec<Box<dyn Directory>>,
    file_system: &F,
    path: Path<'_>,
) -> Result {
    if open.try_reserve(1).is_err() {
        return Err(fs::ALLOCATION_MEMORY_FAILED_NEW);
    }
    open.push(file_system.open_directory(path, OpenDirectoryMode::ALL)?);
    Ok(())
}

/// Copies a file to a path that does not exist yet, in pieces with the size of `buffer`.
pub fn copy_file<D: FileSystem + ?Sized, S: FileSystem + ?Sized>(
    destination_file_system: &D,
    source_file_system: &S,
    destination: Path<'_>,
    source: Path<'_>,
    buffer: &mut [u8],
) -> Result {
    let source = source_file_system.open_file(source, OpenMode::READ)?;
    let size = source.size()?;

    destination_file_system.create_file(destination, size, CreateOption::empty())?;
    let destination = destination_file_system.open_file(destination, OpenMode::WRITE)?;

    let mut offset = 0;
    while offset < size {
        let read_size = source.read(offset, buffer, ReadOption::empty())?;
        // Upstream would try again forever when the file has become shorter.
        if read_size == 0 {
            return Err(fs::OUT_OF_RANGE);
        }
        destination.write(offset, &buffer[..read_size], WriteOption::empty())?;
        offset += read_size as i64;
    }
    Ok(())
}

/// Copies what is in a directory to another one that exists.
pub fn copy_directory_recursively<D: FileSystem + ?Sized, S: FileSystem + ?Sized>(
    destination_file_system: &D,
    source_file_system: &S,
    destination: Path<'_>,
    source: Path<'_>,
    buffer: &mut [u8],
) -> Result {
    let mut destination = destination.to_buf()?;
    iterate_directory_recursively(source_file_system, source, |visit, source| match visit {
        Visit::EnterDirectory(entry) => {
            destination.append_child(entry.name())?;
            destination_file_system.create_directory(destination.as_path())
        }
        Visit::ExitDirectory => destination.remove_child(),
        Visit::File(entry) => {
            destination.append_child(entry.name())?;
            copy_file(
                destination_file_system,
                source_file_system,
                destination.as_path(),
                source,
                buffer,
            )?;
            destination.remove_child()
        }
    })
}

/// Returns whether there is a file at a path.
pub fn has_file<F: FileSystem + ?Sized>(file_system: &F, path: Path<'_>) -> Result<bool> {
    has_entry(file_system, path, DirectoryEntryType::FILE)
}

/// Returns whether there is a directory at a path.
pub fn has_directory<F: FileSystem + ?Sized>(file_system: &F, path: Path<'_>) -> Result<bool> {
    has_entry(file_system, path, DirectoryEntryType::DIRECTORY)
}

fn has_entry<F: FileSystem + ?Sized>(
    file_system: &F,
    path: Path<'_>,
    entry_type: DirectoryEntryType,
) -> Result<bool> {
    match file_system.entry_type(path) {
        Ok(found) => Ok(found == entry_type),
        Err(error) if error.code() == fs::PATH_NOT_FOUND => Ok(false),
        Err(error) => Err(error),
    }
}

/// Creates a directory and the ones above it if nothing is at the path.
///
/// Like upstream, this also succeeds if there is a file at the path. A file above it is an error.
pub fn ensure_directory<F: FileSystem + ?Sized>(file_system: &F, path: Path<'_>) -> Result {
    match file_system.entry_type(path) {
        Ok(_) => return Ok(()),
        Err(error) if error.code() == fs::PATH_NOT_FOUND => {}
        Err(error) => return Err(error),
    }

    for prefix in path.prefixes() {
        let entry_type = match file_system.entry_type(prefix) {
            Err(error) if error.code() == fs::PATH_NOT_FOUND => {
                file_system.create_directory(prefix)?;
                file_system.entry_type(prefix)?
            }
            result => result?,
        };
        if entry_type == DirectoryEntryType::FILE {
            return Err(fs::PATH_ALREADY_EXISTS);
        }
    }
    Ok(())
}

/// Tries again for up to a second while somebody else has the target of `operation` open.
pub fn retry_finitely_for_target_locked<T>(operation: impl FnMut() -> Result<T>) -> Result<T> {
    retry(operation, TimeSpan::from_millis(100), 10)
}

/// Like [`retry_finitely_for_target_locked`], for targets that are only open for a moment.
pub fn retry_to_avoid_target_locked<T>(operation: impl FnMut() -> Result<T>) -> Result<T> {
    retry(operation, TimeSpan::from_millis(2), 25)
}

fn retry<T>(
    mut operation: impl FnMut() -> Result<T>,
    interval: TimeSpan,
    max_retries: usize,
) -> Result<T> {
    let mut result = operation();
    for _ in 0..max_retries {
        match result {
            Err(error) if error.code() == fs::TARGET_LOCKED => {}
            _ => break,
        }
        thread::sleep(interval);
        result = operation();
    }
    result
}

/// Limits how many things can be open at the same time.
#[doc(alias = "SemaphoreAdaptor")]
pub struct OpenCountLimit(Semaphore);

impl OpenCountLimit {
    pub fn new(max: u32) -> Self {
        Self(Semaphore::new(max, max))
    }

    /// Takes `count` places until the result is dropped, or fails with [`fs::OPEN_COUNT_LIMIT`].
    ///
    /// `pinned` stays alive for as long.
    #[doc(alias("MakeUniqueLockWithPin", "TryAcquireCountSemaphore"))]
    pub fn acquire<T>(self: &Arc<Self>, count: u32, pinned: T) -> Result<OpenCountLock<T>> {
        let mut lock = OpenCountLock {
            limit: self.clone(),
            count: 0,
            pinned,
        };
        for _ in 0..count {
            if !self.0.try_acquire() {
                return Err(fs::OPEN_COUNT_LIMIT);
            }
            lock.count += 1;
        }
        Ok(lock)
    }
}

impl fmt::Debug for OpenCountLimit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenCountLimit").finish_non_exhaustive()
    }
}

/// Places of an [`OpenCountLimit`], which are free again when this is dropped.
#[doc(alias("IUniqueLock", "UniqueLockWithPin", "MultiLockWithPin"))]
#[derive(Debug)]
pub struct OpenCountLock<T> {
    limit: Arc<OpenCountLimit>,
    count: u32,
    pinned: T,
}

impl<T> OpenCountLock<T> {
    pub fn pinned(&self) -> &T {
        &self.pinned
    }
}

impl<T> Drop for OpenCountLock<T> {
    fn drop(&mut self) {
        if self.count > 0 {
            self.limit.0.release(self.count);
        }
    }
}
