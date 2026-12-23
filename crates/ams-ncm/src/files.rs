// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the modules need on top of the traits of file systems.

use ams_fs::{DirectoryEntryType, File, FileSystem, OpenDirectoryMode, Path, ReadOption};
use ams_os::target_firmware;
use ams_results::{Result, fs};
use ams_sf::TargetFirmware;

fn has_entry(
    file_system: &dyn FileSystem,
    path: Path<'_>,
    entry_type: DirectoryEntryType,
) -> Result<bool> {
    match file_system.entry_type(path) {
        Ok(found) => Ok(found == entry_type),
        Err(fs::PATH_NOT_FOUND) => Ok(false),
        Err(error) => Err(error),
    }
}

pub fn has_file(file_system: &dyn FileSystem, path: Path<'_>) -> Result<bool> {
    has_entry(file_system, path, DirectoryEntryType::FILE)
}

pub fn has_directory(file_system: &dyn FileSystem, path: Path<'_>) -> Result<bool> {
    has_entry(file_system, path, DirectoryEntryType::DIRECTORY)
}

/// Creates a directory and all directories above it that are missing.
pub fn ensure_directory(file_system: &dyn FileSystem, path: Path<'_>) -> Result {
    match file_system.entry_type(path) {
        Ok(_) => return Ok(()),
        Err(fs::PATH_NOT_FOUND) => {}
        Err(error) => return Err(error),
    }
    for directory in path.prefixes().filter(|directory| *directory != Path::ROOT) {
        match file_system.entry_type(directory) {
            Ok(DirectoryEntryType::FILE) => return Err(fs::PATH_ALREADY_EXISTS),
            Ok(_) => {}
            Err(fs::PATH_NOT_FOUND) => file_system.create_directory(directory)?,
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// Creates all directories above a path that are missing.
pub fn ensure_parent_directory(file_system: &dyn FileSystem, path: Path<'_>) -> Result {
    let mut parent = path.to_buf()?;
    parent.remove_child()?;
    ensure_directory(file_system, parent.as_path())
}

/// Removes everything in a directory.
pub fn clean_directory(file_system: &dyn FileSystem, path: Path<'_>) -> Result {
    if target_firmware() >= TargetFirmware::V3_0_0 {
        file_system.clean_directory_recursively(path)
    } else {
        file_system.delete_directory_recursively(path)?;
        file_system.create_directory(path)
    }
}

/// Returns the mode for all entries of a directory, without the sizes of files where that works.
pub fn all_entries() -> OpenDirectoryMode {
    if target_firmware() >= TargetFirmware::V2_0_0 {
        OpenDirectoryMode::ALL | OpenDirectoryMode::NOT_REQUIRE_FILE_SIZE
    } else {
        OpenDirectoryMode::ALL
    }
}

/// Fills the buffer, or fails when the file ends before that.
pub fn read_exact(file: &dyn File, offset: i64, buffer: &mut [u8]) -> Result {
    if file.read(offset, buffer, ReadOption::empty())? != buffer.len() {
        return Err(fs::OUT_OF_RANGE);
    }
    Ok(())
}
