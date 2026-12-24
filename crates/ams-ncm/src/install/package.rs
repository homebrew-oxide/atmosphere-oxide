// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::boxed::Box;
use alloc::sync::Arc;
use core::fmt;

use ams_fs::{
    DirectoryEntry, File, FileStorage, OpenDirectoryMode, OpenMode, PathBuf, ReadOption, try_arc,
};
use ams_fssystem_fs::{PartitionFileSystem, PartitionFormat};
use ams_ncm_types::{ContentId, ContentMetaKey, ContentType, StorageId};
use ams_os::Mutex;
use ams_results::{Result, ncm};
use bytemuck::Zeroable;

use super::{
    InstallConfig, InstallContentMetaInfo, InstallSource, InstallTask, InstallTaskOptions,
    MemoryInstallTaskData, PlaceHolderWriter,
};
use crate::meta::FirmwareVariationId;
use crate::{ContentManager, ContentRoot, Path, Platform};

/// The memory for the way from a package to the placeholders.
pub type PackageBuffer = Box<dyn AsMut<[u8]> + Send>;

/// The files of a package.
pub(super) struct PackageFiles {
    root: ContentRoot,
    buffer: Mutex<PackageBuffer>,
}

impl PackageFiles {
    pub fn new(root: ContentRoot, buffer: PackageBuffer) -> Self {
        Self {
            root,
            buffer: Mutex::new(buffer),
        }
    }

    pub fn write_place_holder(&self, writer: &mut PlaceHolderWriter<'_>) -> Result {
        let id = writer.content_id();
        let path = match writer.content_type() {
            ContentType::META => PathBuf::fixed(format_args!("/{id}.cnmt.nca")),
            _ => PathBuf::fixed(format_args!("/{id}.nca")),
        }?;
        let file = self.root.open_file(path.as_path(), OpenMode::READ)?;
        let mut buffer = self.buffer.lock();
        let buffer = (**buffer).as_mut();
        loop {
            let size = file.read(writer.written(), buffer, ReadOption::empty())?;
            if size == 0 {
                return Ok(());
            }
            writer.write(&buffer[..size])?;
        }
    }
}

impl ContentRoot {
    /// Opens a package that is a single file, for a [`PackageInstallTask`].
    #[doc(alias = "SubmissionPackageInstallTask")]
    pub fn from_submission_package(file: Box<dyn File>) -> Result<Self> {
        let storage = try_arc(FileStorage::new(file), ncm::ALLOCATION_FAILED)?;
        let files = PartitionFileSystem::new(storage, PartitionFormat::Plain)?;
        let files = try_arc(files, ncm::ALLOCATION_FAILED)?;
        // No other process opens the files.
        Self::new(files, ams_fs::Path::ROOT, Path::EMPTY)
    }
}

/// A directory with the contents of one or more programs, for example an application with its
/// patch.
#[doc(alias = "PackageInstallTaskBase")]
pub struct PackageSource(PackageFiles);

impl PackageSource {
    /// The files are in the root of the package.
    pub fn new(package: ContentRoot, buffer: PackageBuffer) -> Self {
        Self(PackageFiles::new(package, buffer))
    }
}

/// Installs a package. A restart in the middle loses it.
pub type PackageInstallTask = InstallTask<PackageSource>;

impl PackageInstallTask {
    #[doc(alias = "Initialize")]
    pub fn from_package(
        manager: Arc<dyn ContentManager>,
        platform: Arc<dyn Platform>,
        package: ContentRoot,
        storage_id: StorageId,
        buffer: PackageBuffer,
        ignore_ticket: bool,
    ) -> Result<Self> {
        let config = if ignore_ticket {
            InstallConfig::IGNORE_TICKET
        } else {
            InstallConfig::empty()
        };
        Self::new(
            manager,
            platform,
            PackageSource::new(package, buffer),
            Box::new(MemoryInstallTaskData::new()),
            InstallTaskOptions {
                storage_id,
                config,
                firmware_variation_id: FirmwareVariationId::default(),
            },
        )
    }
}

impl InstallSource for PackageSource {
    fn prepare_content_metas(&self, task: &InstallTask<Self>) -> Result {
        let root = &self.0.root;
        let directory = root.file_system()?.open_directory(
            root.resolve(ams_fs::Path::ROOT)?.as_path(),
            OpenDirectoryMode::FILE,
        )?;
        let mut entry = DirectoryEntry::zeroed();
        while directory.read(core::slice::from_mut(&mut entry))? != 0 {
            if entry.name().ends_with(b".cnmt.nca") {
                let id = entry
                    .name()
                    .get(..32)
                    .and_then(ContentId::parse)
                    .ok_or(ncm::INVALID_PACKAGE_FORMAT)?;
                let info = InstallContentMetaInfo::new(id, entry.file_size, None);
                task.prepare_content_meta(&info, None, None)?;
            }
        }
        Ok(())
    }

    fn content_meta_info(&self, _key: ContentMetaKey) -> Result<InstallContentMetaInfo> {
        Err(ncm::CONTENT_NOT_FOUND)
    }

    fn write_place_holder(
        &self,
        _key: ContentMetaKey,
        writer: &mut PlaceHolderWriter<'_>,
    ) -> Result {
        self.0.write_place_holder(writer)
    }
}

impl fmt::Debug for PackageSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("PackageSource").field(&self.0.root).finish()
    }
}
