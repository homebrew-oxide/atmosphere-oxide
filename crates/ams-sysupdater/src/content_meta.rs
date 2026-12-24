// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Opens archives with content metas in this program.
//!
//! The file system service refuses archives in directories on the SD card.

use alloc::sync::Arc;
use core::fmt;

use ams_fs::{ContentAttributes, FileStorage, FileSystem, OpenMode, PathBuf, PathFlags, try_arc};
use ams_fs_client::{CONTENT_STORAGE_SYSTEM_MOUNT_NAME, SD_CARD_FILE_SYSTEM_MOUNT_NAME};
use ams_fssrv::{StorageOnNcaCreator, create_partition_file_system, create_rom_file_system};
use ams_fssystem::{NcaContentType, NcaDistributionType, NcaFsType};
use ams_ncm::{Path, Platform, RemotePlatform, RightsId};
use ams_ncm_types::ProgramId;
use ams_results::{Result, fs};

use crate::Console;

pub const SD_CARD: &[u8] = SD_CARD_FILE_SYSTEM_MOUNT_NAME.as_bytes();
const SYSTEM_CONTENTS: &[u8] = CONTENT_STORAGE_SYSTEM_MOUNT_NAME.as_bytes();

const ARCHIVE_EXTENSION: &[u8] = b".nca";
const PACKAGE_EXTENSION: &[u8] = b".nsp";
const EXTENSION_LENGTH: usize = 4;

/// Opens content metas on the SD card and among the contents of the system.
///
/// The archives can be files of a package with the extension `.nsp`.
#[doc(alias = "MountSdCardContentMeta")]
pub struct ContentMetas {
    console: Arc<dyn Console>,
    creator: StorageOnNcaCreator,
    platform: RemotePlatform,
}

impl fmt::Debug for ContentMetas {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ContentMetas").finish_non_exhaustive()
    }
}

impl ContentMetas {
    pub fn new(console: Arc<dyn Console>, creator: StorageOnNcaCreator) -> Self {
        let platform = RemotePlatform::new(console.is_development());
        Self {
            console,
            creator,
            platform,
        }
    }

    /// Opens the file system that a path starts with. Returns the rest of the path, too.
    #[doc(alias = "ParseMountName")]
    fn open_root<'a>(&self, path: &'a [u8]) -> Result<(Arc<dyn FileSystem>, &'a [u8])> {
        if let Some(path) = path.strip_prefix(SD_CARD) {
            Ok((self.console.open_sd_card()?, path))
        } else if let Some(path) = path.strip_prefix(SYSTEM_CONTENTS) {
            Ok((self.console.open_system_contents()?, path))
        } else {
            Err(fs::PATH_NOT_FOUND)
        }
    }

    #[doc(alias = "OpenContentMetaFileSystem")]
    fn open(&self, path: &[u8]) -> Result<Arc<dyn FileSystem>> {
        let path = PathBuf::new(path, PathFlags::MOUNT_NAME)?;
        let (mut file_system, path) = self.open_root(path.as_path().as_bytes())?;
        let mut path = check_name(path)?;
        if let Ok((package, rest)) = open_package(&file_system, path) {
            file_system = package;
            path = rest;
        }

        let path = PathBuf::any(path)?;
        let file = FileStorage::open(&file_system, path.as_path(), OpenMode::READ)?;
        let error = fs::ALLOCATION_MEMORY_FAILED_IN_NCA_FILE_SYSTEM_SERVICE_IMPL_B;
        let reader = self.creator.create_nca_reader(try_arc(file, error)?)?;
        if reader.header().content_type != NcaContentType::META {
            return Err(fs::PRECONDITION_VIOLATION.into());
        }
        if reader.header().distribution_type == NcaDistributionType::GAME_CARD {
            return Err(fs::PERMISSION_DENIED.into());
        }

        let section = self.creator.create(reader, 0)?;
        match section.header_reader.header().fs_type {
            NcaFsType::PARTITION_FS => create_partition_file_system(section.storage),
            NcaFsType::ROM_FS => create_rom_file_system(section.storage),
            _ => Err(fs::INVALID_NCA_FILE_SYSTEM_TYPE),
        }
    }
}

/// Checks that a path is the one of an archive or of a package with archives, and removes the colon
/// after the name of the file system.
#[doc(alias = "CheckNcaOrNsp")]
fn check_name(path: &[u8]) -> Result<&[u8]> {
    let path = path.strip_prefix(b":").ok_or(fs::PATH_NOT_FOUND)?;
    let is_valid = path.len() > EXTENSION_LENGTH
        && [ARCHIVE_EXTENSION, PACKAGE_EXTENSION]
            .iter()
            .any(|extension| path[path.len() - EXTENSION_LENGTH..].eq_ignore_ascii_case(extension));
    match is_valid {
        true => Ok(path),
        false => Err(fs::PATH_NOT_FOUND),
    }
}

/// Opens the package that a path goes through. Returns the path in the package, too.
#[doc(alias = "ParseNsp")]
fn open_package<'a>(
    file_system: &Arc<dyn FileSystem>,
    path: &'a [u8],
) -> Result<(Arc<dyn FileSystem>, &'a [u8])> {
    let is_end = |start: usize| matches!(path.get(start + EXTENSION_LENGTH), None | Some(b'/'));
    let end = path
        .windows(EXTENSION_LENGTH)
        .enumerate()
        .find(|(start, text)| text.eq_ignore_ascii_case(PACKAGE_EXTENSION) && is_end(*start))
        .map(|(start, _)| start + EXTENSION_LENGTH)
        .ok_or(fs::PATH_NOT_FOUND)?;
    let (path, rest) = path.split_at(end);
    let path = PathBuf::any(path)?;
    let file = FileStorage::open(file_system, path.as_path(), OpenMode::READ)?;
    let error = fs::ALLOCATION_MEMORY_FAILED_IN_NCA_FILE_SYSTEM_SERVICE_IMPL_A;
    Ok((create_partition_file_system(try_arc(file, error)?)?, rest))
}

impl Platform for ContentMetas {
    fn rights_id(&self, path: &Path, attributes: ContentAttributes) -> Result<RightsId> {
        self.platform.rights_id(path, attributes)
    }

    fn program_id(&self, path: &Path, attributes: ContentAttributes) -> Result<ProgramId> {
        self.platform.program_id(path, attributes)
    }

    fn open_content_meta(
        &self,
        path: &Path,
        _attributes: ContentAttributes,
    ) -> Result<Arc<dyn FileSystem>> {
        self.open(path.as_bytes())
    }

    fn is_development(&self) -> bool {
        self.platform.is_development()
    }
}
