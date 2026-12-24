// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::boxed::Box;
use alloc::sync::Arc;
use core::fmt;

use ams_fs::{FileSystem, Path, PathBuf};
use ams_ncm_types::{
    ApplicationId, ContentInstallType, ContentMetaKey, ContentMetaType, ContentType,
    StorageContentMetaKey, StorageId,
};
use ams_results::{Result, ncm};
use bytemuck::Zeroable;

use super::package::PackageFiles;
use super::{
    FileInstallTaskData, InstallConfig, InstallContentMetaInfo, InstallSource, InstallTask,
    InstallTaskOptions, ListContentMetaKeyFilter, PackageBuffer, PlaceHolderWriter,
};
use crate::meta::{FirmwareVariationId, InstallContentMetaReader};
use crate::{
    ContentInfo, ContentManager, ContentMetaDatabase, ContentMetaDatabaseBuilder, ContentRoot,
    Platform, storage_list,
};

/// How many content metas a system update can have.
#[doc(alias = "GameCardMaxContentMetaCount")]
const MAX_CONTENT_METAS: u32 = 0x800;

/// The kind of a system update.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SystemUpdateOptions {
    pub requires_ex_fat_driver: bool,
    pub firmware_variation_id: FirmwareVariationId,
    /// Also installs what is older than the version on the console, and removes that one.
    #[doc(alias = "PackageSystemDowngradeTask")]
    pub allows_downgrade: bool,
}

struct ContextFile {
    file_system: Arc<dyn FileSystem>,
    path: PathBuf,
}

/// A directory with a system update.
///
/// While it exists, the database of the game card has the content metas of the update.
pub struct SystemUpdateSource {
    files: PackageFiles,
    allows_downgrade: bool,
    manager: Arc<dyn ContentManager>,
    database: Arc<dyn ContentMetaDatabase>,
    context: Option<ContextFile>,
}

/// Installs a system update of a package.
pub type PackageSystemUpdateTask = InstallTask<SystemUpdateSource>;

impl PackageSystemUpdateTask {
    /// The files are in the root of the package. The task creates a file for its state, which it
    /// deletes at the end.
    #[doc(alias = "Initialize")]
    pub fn from_system_update(
        manager: Arc<dyn ContentManager>,
        platform: Arc<dyn Platform>,
        package: ContentRoot,
        context_file_system: Arc<dyn FileSystem>,
        context_path: Path<'_>,
        buffer: PackageBuffer,
        options: &SystemUpdateOptions,
    ) -> Result<Self> {
        let source = SystemUpdateSource::new(
            manager.clone(),
            &*platform,
            package,
            buffer,
            options.allows_downgrade,
        );
        let mut source = source?;

        let _ = context_file_system.delete_file(context_path);
        FileInstallTaskData::create(&context_file_system, context_path, MAX_CONTENT_METAS)?;
        source.context = Some(ContextFile {
            file_system: context_file_system.clone(),
            path: context_path.to_buf()?,
        });
        let data = FileInstallTaskData::open(context_file_system, context_path)?;

        let mut config = InstallConfig::SYSTEM_UPDATE;
        config.set(
            InstallConfig::REQUIRES_EX_FAT_DRIVER,
            options.requires_ex_fat_driver,
        );
        Self::new(
            manager,
            platform,
            source,
            Box::new(data),
            InstallTaskOptions {
                storage_id: StorageId::BUILT_IN_SYSTEM,
                config,
                firmware_variation_id: options.firmware_variation_id,
            },
        )
    }

    /// Returns the key of the system update that the task installs.
    #[doc(alias = "GetSystemUpdateMetaKey")]
    pub fn system_update_meta_key(&self) -> Option<ContentMetaKey> {
        let mut keys = [StorageContentMetaKey::zeroed(); 0x10];
        let mut offset = 0;
        loop {
            let filter = ListContentMetaKeyFilter::ALL;
            let count = self.list_content_meta_key(&mut keys, offset, filter).ok()?;
            if count == 0 {
                return None;
            }
            let mut keys = keys[..count].iter().map(|entry| entry.key);
            if let Some(key) = keys.find(|key| key.content_type == ContentMetaType::SYSTEM_UPDATE) {
                return Some(key);
            }
            offset += count;
        }
    }
}

impl SystemUpdateSource {
    fn new(
        manager: Arc<dyn ContentManager>,
        platform: &dyn Platform,
        package: ContentRoot,
        buffer: PackageBuffer,
        allows_downgrade: bool,
    ) -> Result<Self> {
        manager.activate_content_meta_database(StorageId::GAME_CARD)?;
        let database = manager
            .open_content_meta_database(StorageId::GAME_CARD)
            .inspect_err(|_| {
                let _ = manager.inactivate_content_meta_database(StorageId::GAME_CARD);
            })?;
        let source = Self {
            files: PackageFiles::new(package.clone(), buffer),
            allows_downgrade,
            manager,
            database,
            context: None,
        };
        let builder = ContentMetaDatabaseBuilder::new(&*source.database, platform);
        builder.cleanup()?;
        builder.build_from_package(&package)?;
        Ok(source)
    }

    /// Finds the content that has a content meta.
    #[doc(alias = "GetContentInfoOfContentMeta")]
    fn content_info(&self, key: ContentMetaKey) -> Result<ContentInfo> {
        let mut info = ContentInfo::zeroed();
        for offset in 0.. {
            let infos = core::slice::from_mut(&mut info);
            if self.database.list_content_info(infos, key, offset)? == 0 {
                break;
            }
            if info.content_type == ContentType::META {
                return Ok(info);
            }
        }
        Err(ncm::CONTENT_INFO_NOT_FOUND)
    }
}

impl InstallSource for SystemUpdateSource {
    fn prepare_content_metas(&self, task: &InstallTask<Self>) -> Result {
        let mut key = ContentMetaKey::default();
        let count = self.database.list(
            core::slice::from_mut(&mut key),
            ContentMetaType::SYSTEM_UPDATE,
            ApplicationId::INVALID,
            0,
            u64::MAX,
            ContentInstallType::FULL,
        )?;
        if count.written == 0 {
            return Err(ncm::SYSTEM_UPDATE_NOT_FOUND_IN_PACKAGE);
        }
        task.prepare_content_meta(&self.content_meta_info(key)?, Some(key), None)
    }

    fn content_meta_info(&self, key: ContentMetaKey) -> Result<InstallContentMetaInfo> {
        let info = self.content_info(key)?;
        Ok(InstallContentMetaInfo::new(
            info.content_id,
            info.size() as i64,
            Some(key),
        ))
    }

    fn prepare_dependency(&self, task: &InstallTask<Self>) -> Result {
        task.prepare_system_update_dependency()
    }

    fn is_wanted(&self, task: &InstallTask<Self>, key: ContentMetaKey) -> Result<bool> {
        Ok(self.allows_downgrade || task.is_newer_than_installed(key)?)
    }

    fn write_place_holder(
        &self,
        _key: ContentMetaKey,
        writer: &mut PlaceHolderWriter<'_>,
    ) -> Result {
        self.files.write_place_holder(writer)
    }

    fn before_commit(&self, task: &InstallTask<Self>) -> Result {
        if !self.allows_downgrade {
            return Ok(());
        }
        for index in 0..task.count() {
            let content_meta = task.content_meta(index)?;
            let key = InstallContentMetaReader::new(&content_meta)?.key();
            for &storage_id in storage_list(task.storage_id()) {
                let Ok(database) = self.manager.open_content_meta_database(storage_id) else {
                    continue;
                };
                // System contents belong to no application, so that this finds all of the type.
                // Those that are not in the older version have to go, too.
                let mut keys = [ContentMetaKey::default(); 0x40];
                let count = database.list(
                    &mut keys,
                    key.content_type,
                    ApplicationId(key.id),
                    0,
                    u64::MAX,
                    ContentInstallType::FULL,
                );
                for key in &keys[..count.map_or(0, |count| count.written)] {
                    let _ = database.remove(*key);
                }
            }
        }
        Ok(())
    }
}

impl Drop for SystemUpdateSource {
    fn drop(&mut self) {
        if let Some(context) = &self.context {
            let _ = context.file_system.delete_file(context.path.as_path());
        }
        let _ = self
            .manager
            .inactivate_content_meta_database(StorageId::GAME_CARD);
    }
}

impl fmt::Debug for SystemUpdateSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SystemUpdateSource")
            .field("allows_downgrade", &self.allows_downgrade)
            .finish_non_exhaustive()
    }
}
