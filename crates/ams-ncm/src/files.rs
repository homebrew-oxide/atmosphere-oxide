// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the modules need on top of the traits of file systems.

use ams_fs::{FileSystem, OpenDirectoryMode, Path, ensure_directory};
use ams_os::target_firmware;
use ams_results::Result;
use ams_sf::TargetFirmware;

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
