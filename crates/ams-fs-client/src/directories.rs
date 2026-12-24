// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What programs often do with paths of mounted file systems that may not exist.
//!
//! These functions never get into the access log, and their errors never end the program.

use ams_fs::{FileSystem, Path};
use ams_results::Result;

use crate::mount_name::until_zero;
use crate::mount_table::find_with_path;

fn on_path<T>(
    path: impl AsRef<[u8]>,
    operation: impl FnOnce(&dyn FileSystem, Path<'_>) -> Result<T>,
) -> Result<T> {
    let (accessor, sub_path) = find_with_path(until_zero(path.as_ref()))?;
    accessor.with_path(sub_path, operation)
}

/// Returns whether there is a file at a path.
pub fn has_file(path: impl AsRef<[u8]>) -> Result<bool> {
    on_path(path, |file_system, path| {
        ams_fs::has_file(file_system, path)
    })
}

/// Returns whether there is a directory at a path.
pub fn has_directory(path: impl AsRef<[u8]>) -> Result<bool> {
    on_path(path, |file_system, path| {
        ams_fs::has_directory(file_system, path)
    })
}

/// Creates a directory and the ones above it if nothing is at the path.
///
/// Like upstream, this also succeeds if there is a file at the path. A file above it is an error.
pub fn ensure_directory(path: impl AsRef<[u8]>) -> Result {
    on_path(path, |file_system, path| {
        ams_fs::ensure_directory(file_system, path)
    })
}

/// Creates the directories above a path. The path must not be the root.
pub fn ensure_parent_directory(path: impl AsRef<[u8]>) -> Result {
    on_path(path, |file_system, path| {
        let mut parent = path.to_buf()?;
        parent.remove_child()?;
        ams_fs::ensure_directory(file_system, parent.as_path())
    })
}
