// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What programs often do with paths that may not exist.

use ams_results::{Result, fs};

use crate::{DirectoryEntryType, FileSystem, Path};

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
    Ok(find_entry(file_system, path)? == Some(entry_type))
}

fn find_entry<F: FileSystem + ?Sized>(
    file_system: &F,
    path: Path<'_>,
) -> Result<Option<DirectoryEntryType>> {
    match file_system.entry_type(path) {
        Ok(entry_type) => Ok(Some(entry_type)),
        Err(error) if error.code() == fs::PATH_NOT_FOUND => Ok(None),
        Err(error) => Err(error),
    }
}

/// Creates a directory and the ones above it if nothing is at the path.
///
/// Like upstream, this also succeeds if there is a file at the path. A file above it is an error.
pub fn ensure_directory<F: FileSystem + ?Sized>(file_system: &F, path: Path<'_>) -> Result {
    if find_entry(file_system, path)?.is_some() {
        return Ok(());
    }
    for prefix in path.prefixes() {
        let entry_type = match find_entry(file_system, prefix)? {
            Some(entry_type) => entry_type,
            None => {
                file_system.create_directory(prefix)?;
                file_system.entry_type(prefix)?
            }
        };
        if entry_type == DirectoryEntryType::FILE {
            return Err(fs::PATH_ALREADY_EXISTS);
        }
    }
    Ok(())
}
