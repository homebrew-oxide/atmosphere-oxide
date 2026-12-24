// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;
use core::sync::atomic::{AtomicBool, Ordering};

use ams_crypto::Digest as _;
use ams_fs::{ContentAttributes, File, OpenMode};
use ams_ncm_types::{
    ApplicationContentMetaKey, ContentId, ContentMetaKey, ContentMetaType, ContentType,
    PlaceHolderId, StorageContentMetaKey, StorageId,
};
use ams_os::{Mutex, system_tick, target_firmware, tick_to_time_span};
use ams_results::{Error, Result, ncm};
use ams_sf::TargetFirmware;
use ams_util::TimeSpan;

use super::{
    InstallConfig, InstallContentMetaInfo, InstallProgress, InstallProgressState, InstallTaskData,
    InstallTaskOccupiedSize, InstallThroughput, ListContentMetaKeyFilter,
    SystemUpdateTaskApplyInfo,
};
use crate::hash::Sha256;
use crate::meta::{
    AddOnContentMetaExtendedHeader, ApplicationMetaExtendedHeader, ExtendedDataSource,
    FirmwareVariationId, InstallContentInfo, InstallContentMetaReader, InstallContentMetaWriter,
    InstallState, MetaPart, PackagedContentMetaReader, PatchMetaExtendedDataReader,
    PatchMetaExtendedHeader, find_meta_file, read_variation_content_metas, try_read_content_meta,
};
use crate::{
    ContentInfo, ContentManager, ContentMetaAttributes, ContentMetaInfo, ContentStorage,
    MAX_CLUSTER_SIZE, Path, Platform, RightsId, calculate_required_size,
    select_downloadable_storage, storage_list,
};

/// What an installation gets its contents from.
pub trait InstallSource: Send + Sync + Sized {
    /// Adds the content metas that the installation starts with.
    #[doc(alias = "PrepareInstallContentMetaData")]
    fn prepare_content_metas(&self, task: &InstallTask<Self>) -> Result;

    /// Finds a content meta that another one needs.
    #[doc(alias = "GetInstallContentMetaInfo")]
    fn content_meta_info(&self, key: ContentMetaKey) -> Result<InstallContentMetaInfo>;

    /// Adds the content metas that those of the start need.
    fn prepare_dependency(&self, _task: &InstallTask<Self>) -> Result {
        Ok(())
    }

    /// Returns whether to install a content meta that another one needs. The console could have a
    /// newer version.
    #[doc(alias = "PrepareContentMetaIfLatest")]
    fn is_wanted(&self, task: &InstallTask<Self>, key: ContentMetaKey) -> Result<bool> {
        task.is_newer_than_installed(key)
    }

    /// Writes the part of a content that is not in its placeholder yet.
    #[doc(alias = "OnWritePlaceHolder")]
    fn write_place_holder(&self, key: ContentMetaKey, writer: &mut PlaceHolderWriter<'_>)
    -> Result;

    #[doc(alias = "PreCommit")]
    fn before_commit(&self, _task: &InstallTask<Self>) -> Result {
        Ok(())
    }
}

#[derive(Default)]
struct Throughput {
    start: Option<TimeSpan>,
    current: InstallThroughput,
}

struct Shared {
    manager: Arc<dyn ContentManager>,
    is_cancel_requested: AtomicBool,
    progress: Mutex<InstallProgress>,
    throughput: Mutex<Throughput>,
}

impl Shared {
    fn check_cancel(&self, error: Error) -> Result {
        if self.is_cancel_requested.load(Ordering::Relaxed) {
            return Err(error);
        }
        Ok(())
    }

    #[doc(alias = "UpdateThroughputMeasurement")]
    fn add_throughput(&self, size: i64) {
        let mut throughput = self.throughput.lock();
        if let Some(start) = throughput.start {
            throughput.current.installed += size;
            throughput.current.elapsed_time = tick_to_time_span(system_tick()) - start;
        }
    }
}

/// Appends to a placeholder.
pub struct PlaceHolderWriter<'a> {
    shared: &'a Shared,
    content: &'a mut InstallContentInfo,
    hash: Sha256,
}

impl PlaceHolderWriter<'_> {
    pub const fn content_id(&self) -> ContentId {
        self.content.content_id()
    }

    pub const fn content_type(&self) -> ContentType {
        self.content.content_type()
    }

    /// Returns how much of the content is there already.
    pub const fn written(&self) -> i64 {
        self.content.written
    }

    #[doc(alias = "WritePlaceHolderBuffer")]
    pub fn write(&mut self, data: &[u8]) -> Result {
        self.shared
            .check_cancel(ncm::WRITE_PLACE_HOLDER_CANCELLED)?;
        let content = &mut *self.content;
        self.shared
            .manager
            .open_content_storage(content.storage_id)?
            .write_place_holder(content.place_holder_id, content.written, data)?;
        content.written += data.len() as i64;
        if !content.is_temporary() {
            self.shared.progress.lock().installed_size += data.len() as i64;
            self.shared.add_throughput(data.len() as i64);
        }
        self.hash.update(data);
        Ok(())
    }
}

impl fmt::Debug for PlaceHolderWriter<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlaceHolderWriter")
            .field("content", &self.content)
            .finish_non_exhaustive()
    }
}

/// Where an installation goes, and what belongs to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InstallTaskOptions {
    pub storage_id: StorageId,
    pub config: InstallConfig,
    /// The kind of console that a system update is for.
    pub firmware_variation_id: FirmwareVariationId,
}

/// An installation. Other threads can cancel it and ask how far it is.
#[doc(alias = "InstallTaskBase")]
pub struct InstallTask<S> {
    source: S,
    platform: Arc<dyn Platform>,
    data: Mutex<Box<dyn InstallTaskData>>,
    options: InstallTaskOptions,
    shared: Shared,
}

impl<S: InstallSource> InstallTask<S> {
    #[doc(alias = "Initialize")]
    pub fn new(
        manager: Arc<dyn ContentManager>,
        platform: Arc<dyn Platform>,
        source: S,
        data: Box<dyn InstallTaskData>,
        options: InstallTaskOptions,
    ) -> Result<Self> {
        if !options.storage_id.is_installable() {
            return Err(ncm::UNKNOWN_STORAGE);
        }
        let progress = data.progress()?;
        Ok(Self {
            source,
            platform,
            data: Mutex::new(data),
            options,
            shared: Shared {
                manager,
                is_cancel_requested: AtomicBool::new(false),
                progress: Mutex::new(progress),
                throughput: Mutex::new(Throughput::default()),
            },
        })
    }

    pub const fn source(&self) -> &S {
        &self.source
    }

    pub fn manager(&self) -> &dyn ContentManager {
        &*self.shared.manager
    }

    #[doc(alias = "GetInstallStorage")]
    pub const fn storage_id(&self) -> StorageId {
        self.options.storage_id
    }

    pub const fn config(&self) -> InstallConfig {
        self.options.config
    }

    /// Lets [`prepare`](Self::prepare) or [`execute`](Self::execute) stop soon.
    pub fn cancel(&self) {
        self.shared
            .is_cancel_requested
            .store(true, Ordering::Relaxed);
    }

    pub fn reset_cancel(&self) {
        self.shared
            .is_cancel_requested
            .store(false, Ordering::Relaxed);
    }

    /// Returns an error if somebody canceled what the task would do next.
    pub fn can_continue(&self) -> Result {
        match self.progress().state {
            InstallProgressState::NOT_PREPARED | InstallProgressState::DATA_PREPARED => {
                self.shared.check_cancel(ncm::CREATE_PLACE_HOLDER_CANCELLED)
            }
            InstallProgressState::PREPARED => {
                self.shared.check_cancel(ncm::WRITE_PLACE_HOLDER_CANCELLED)
            }
            _ => Ok(()),
        }
    }

    pub fn progress(&self) -> InstallProgress {
        *self.shared.progress.lock()
    }

    pub fn throughput(&self) -> InstallThroughput {
        self.shared.throughput.lock().current
    }

    pub fn reset_last_result(&self) {
        self.set_last_result(Ok(()));
    }

    // The state in memory counts if the one in the file cannot change.

    fn set_last_result(&self, result: Result) {
        let mut progress = self.shared.progress.lock();
        let _ = self.data.lock().set_last_result(result);
        progress.set_last_result(result);
    }

    #[doc(alias = "SetProgressState")]
    fn set_state(&self, state: InstallProgressState) {
        let mut progress = self.shared.progress.lock();
        let _ = self.data.lock().set_state(state);
        progress.state = state;
    }

    #[doc(alias = "SetLastResultOnFailure")]
    fn note_failure(&self, result: Result) -> Result {
        if result.is_err() {
            self.set_last_result(result);
        }
        result
    }

    /// Returns all content metas of the installation.
    fn content_metas(&self) -> impl Iterator<Item = Result<Vec<u8>>> {
        (0..self.count()).map(|index| self.content_meta(index))
    }

    #[doc(alias = "CountInstallContentMetaData")]
    pub fn count(&self) -> usize {
        self.data.lock().count()
    }

    /// Returns a content meta for an [`InstallContentMetaReader`].
    ///
    /// # Panics
    ///
    /// Panics if there is no content meta with this index.
    #[doc(alias = "GetInstallContentMetaData")]
    pub fn content_meta(&self, index: usize) -> Result<Vec<u8>> {
        self.data.lock().get(index)
    }

    /// Changes a content meta, and saves it even if there is an error in the middle.
    fn edit(
        &self,
        index: usize,
        f: impl FnOnce(&mut InstallContentMetaWriter<'_>) -> Result,
    ) -> Result {
        let mut data = self.content_meta(index)?;
        let result = f(&mut InstallContentMetaWriter::new(&mut data)?);
        let saved = self.data.lock().update(index, &data);
        result.and(saved)
    }

    /// Finds out what to install, and creates the placeholders for it.
    pub fn prepare(&self) -> Result {
        self.note_failure(self.prepare_impl())
    }

    fn prepare_impl(&self) -> Result {
        *self.shared.throughput.lock() = Throughput::default();
        if self.progress().state == InstallProgressState::NOT_PREPARED {
            self.source.prepare_content_metas(self)?;
            self.source.prepare_dependency(self)?;
            self.set_state(InstallProgressState::DATA_PREPARED);
        }
        if self.progress().state == InstallProgressState::DATA_PREPARED {
            self.prepare_place_holders()?;
            self.set_state(InstallProgressState::PREPARED);
        }
        Ok(())
    }

    /// Lets the next [`prepare`](Self::prepare) start from the beginning.
    pub fn prepare_again(&self) {
        self.set_state(InstallProgressState::NOT_PREPARED);
    }

    #[doc(alias = "PreparePlaceHolder")]
    fn prepare_place_holders(&self) -> Result {
        /// Two installations could otherwise both count the same free space.
        static MUTEX: Mutex<()> = Mutex::new(());

        let check_cancel = || self.shared.check_cancel(ncm::CREATE_PLACE_HOLDER_CANCELLED);
        let mut total_size = 0;
        for index in 0..self.count() {
            check_cancel()?;
            let _guard = MUTEX.lock();
            self.edit(index, |meta| {
                let storage_id = match meta.reader().storage_id() {
                    StorageId::NONE => select_downloadable_storage(
                        self.manager(),
                        self.storage_id(),
                        meta.reader().calculate_content_required_size(),
                    )?,
                    storage_id => storage_id,
                };
                let storage = self.manager().open_content_storage(storage_id)?;
                meta.set_storage_id(storage_id);
                meta.update_contents(|content| {
                    check_cancel()?;
                    let size = content.size() as i64;
                    if storage.has(content.content_id())? {
                        if content.install_state == InstallState::INSTALLED {
                            total_size += size;
                        }
                        content.install_state = InstallState::ALREADY_EXISTS;
                        return Ok(());
                    }
                    if content.install_state == InstallState::NOT_PREPARED {
                        let place_holder_id = storage.generate_place_holder_id()?;
                        content.place_holder_id = place_holder_id;
                        storage.create_place_holder(place_holder_id, content.content_id(), size)?;
                        content.install_state = InstallState::PREPARED;
                    }
                    content.storage_id = storage_id;
                    total_size += size;
                    Ok(())
                })
            })?;
        }
        self.shared.progress.lock().total_size = total_size;
        Ok(())
    }

    /// Writes all contents that are not there yet.
    pub fn execute(&self) -> Result {
        self.note_failure(self.execute_impl())
    }

    fn execute_impl(&self) -> Result {
        *self.shared.throughput.lock() = Throughput {
            start: Some(tick_to_time_span(system_tick())),
            current: InstallThroughput::default(),
        };
        for index in 0..self.count() {
            self.edit(index, |meta| {
                let key = meta.reader().key();
                meta.update_contents(|content| {
                    if content.install_state == InstallState::PREPARED {
                        self.write_place_holder(key, content)?;
                        content.install_state = InstallState::INSTALLED;
                    }
                    Ok(())
                })
            })?;
        }
        self.set_state(InstallProgressState::DOWNLOADED);
        Ok(())
    }

    pub fn prepare_and_execute(&self) -> Result {
        self.prepare()?;
        self.execute()
    }

    fn write_place_holder(&self, key: ContentMetaKey, content: &mut InstallContentInfo) -> Result {
        let mut writer = PlaceHolderWriter {
            shared: &self.shared,
            hash: if content.is_sha256_calculated() {
                content.sha256()
            } else {
                Sha256::new()
            },
            content,
        };
        let result = self.source.write_place_holder(key, &mut writer);
        let hash = writer.hash;
        content.save_sha256(&hash);
        content.set_sha256_calculated(true);
        result?;

        if content.verify_digest() && hash.finish() != content.digest.0 {
            return Err(ncm::INVALID_CONTENT_HASH);
        }
        if target_firmware() >= TargetFirmware::V2_0_0
            && !self.config().contains(InstallConfig::IGNORE_TICKET)
        {
            // Nothing installs tickets, but a content that has no valid header fails here.
            self.manager()
                .open_content_storage(content.storage_id)?
                .rights_id_from_place_holder_id(
                    content.place_holder_id,
                    content.info.attributes(),
                )?;
        }
        Ok(())
    }

    /// Turns the placeholders into contents, and adds everything to the database.
    pub fn commit(&self) -> Result {
        self.commit_with(None)
    }

    /// Commits a part of the installation. The state stays the same.
    #[doc(alias = "Commit")]
    pub fn commit_keys(&self, keys: &[StorageContentMetaKey]) -> Result {
        self.commit_with(Some(keys))
    }

    fn commit_with(&self, keys: Option<&[StorageContentMetaKey]>) -> Result {
        self.source.before_commit(self)?;
        let result = self.note_failure(self.commit_impl(keys));
        if result.is_err() {
            self.set_state(InstallProgressState::FATAL);
        }
        result
    }

    fn commit_impl(&self, keys: Option<&[StorageContentMetaKey]>) -> Result {
        if self.progress().state != InstallProgressState::DOWNLOADED {
            return Err(ncm::INVALID_INSTALL_TASK_STATE);
        }
        if let Some(keys) = keys {
            self.verify_all_not_committed(keys)?;
        }

        let mut storage_ids = Vec::new();
        for index in 0..self.count() {
            let data = self.content_meta(index)?;
            let reader = InstallContentMetaReader::new(&data)?;
            let is_skipped = keys.is_some_and(|keys| !keys.contains(&storage_key(&reader)));
            if is_skipped || reader.header().committed != 0 {
                continue;
            }
            let storage_id = reader.storage_id();
            self.edit(index, |meta| {
                let content_meta = reader.to_content_meta()?;
                let storage = self.manager().open_content_storage(storage_id)?;
                let database = self.manager().open_content_meta_database(storage_id)?;
                for content in reader.contents() {
                    if content.install_state != InstallState::ALREADY_EXISTS {
                        storage.register(content.place_holder_id, content.content_id())?;
                    }
                }
                database.set(reader.key(), &content_meta)?;
                meta.set_committed();
                Ok(())
            })?;
            if !storage_ids.contains(&storage_id) {
                storage_ids.push(storage_id);
            }
        }
        for storage_id in storage_ids {
            self.manager()
                .open_content_meta_database(storage_id)?
                .commit()?;
        }
        if keys.is_none() {
            self.set_state(InstallProgressState::COMMITTED);
        }
        Ok(())
    }

    fn verify_all_not_committed(&self, keys: &[StorageContentMetaKey]) -> Result {
        let mut count = 0;
        for data in self.content_metas() {
            let data = data?;
            let reader = InstallContentMetaReader::new(&data)?;
            if keys.contains(&storage_key(&reader)) {
                if reader.header().committed != 0 {
                    return Err(ncm::LIST_PARTIALLY_NOT_COMMITTED);
                }
                count += 1;
            }
        }
        if count != keys.len() {
            return Err(ncm::LIST_PARTIALLY_NOT_COMMITTED);
        }
        Ok(())
    }

    /// Deletes all placeholders, and forgets the installation.
    pub fn cleanup(&self) -> Result {
        for data in self.content_metas() {
            let _ = self.cleanup_one(&data?);
        }
        self.data.lock().cleanup()?;
        *self.shared.progress.lock() = InstallProgress::default();
        Ok(())
    }

    fn cleanup_one(&self, content_meta: &[u8]) -> Result {
        let reader = InstallContentMetaReader::new(content_meta)?;
        if reader.storage_id() == StorageId::NONE {
            return Ok(());
        }
        let storage = self.manager().open_content_storage(reader.storage_id())?;
        for content in reader.contents() {
            if matches!(
                content.install_state,
                InstallState::PREPARED | InstallState::INSTALLED
            ) {
                let _ = storage.delete_place_holder(content.place_holder_id);
            }
        }
        Ok(())
    }

    /// Removes content metas and their placeholders from the installation.
    #[doc(alias = "DeleteInstallContentMetaData")]
    pub fn delete_content_metas(&self, keys: &[ContentMetaKey]) -> Result {
        for data in self.content_metas() {
            let data = data?;
            if keys.contains(&InstallContentMetaReader::new(&data)?.key()) {
                self.cleanup_one(&data)?;
            }
        }
        self.data.lock().delete(keys)
    }

    /// Writes a content meta of the source to a placeholder.
    ///
    /// It is temporary if the installation goes elsewhere, unless `is_temporary` says something
    /// else.
    pub fn write_content_meta_to_place_holder(
        &self,
        storage: &dyn ContentStorage,
        info: &InstallContentMetaInfo,
        is_temporary: Option<bool>,
    ) -> Result<InstallContentInfo> {
        let place_holder_id = storage.generate_place_holder_id()?;
        storage.create_place_holder(place_holder_id, info.content_id, info.content_size)?;
        let mut content = self.install_content_info(info, place_holder_id);
        content.install_state = InstallState::PREPARED;
        content.storage_id = StorageId::BUILT_IN_SYSTEM;
        content
            .set_temporary(is_temporary.unwrap_or(self.storage_id() != StorageId::BUILT_IN_SYSTEM));
        let key = info.key().unwrap_or_default();
        if let Err(error) = self.write_place_holder(key, &mut content) {
            let _ = storage.delete_place_holder(place_holder_id);
            return Err(error);
        }
        content.install_state = InstallState::INSTALLED;
        Ok(content)
    }

    #[doc(alias = "MakeInstallContentInfoFrom")]
    fn install_content_info(
        &self,
        info: &InstallContentMetaInfo,
        place_holder_id: PlaceHolderId,
    ) -> InstallContentInfo {
        let content = ContentInfo::new(
            info.content_id,
            info.content_size as u64,
            ContentInfo::DEFAULT_ATTRIBUTES,
            ContentType::META,
            0,
        );
        let meta_type = info.key().unwrap_or_default().content_type;
        let mut content = InstallContentInfo::new(content, meta_type);
        content.place_holder_id = place_holder_id;
        if let Some(digest) = info.digest() {
            content.digest = digest;
            content.set_verify_digest(true);
        }
        content
    }

    /// Adds a content meta of the source to the installation.
    ///
    /// Fails if it does not have the `expected_key`. With a `source_version` the installation only
    /// gets the difference to this version.
    pub fn prepare_content_meta(
        &self,
        info: &InstallContentMetaInfo,
        expected_key: Option<ContentMetaKey>,
        source_version: Option<u32>,
    ) -> Result {
        let storage = self
            .manager()
            .open_content_storage(StorageId::BUILT_IN_SYSTEM)?;
        let mut content = self.write_content_meta_to_place_holder(&*storage, info, None)?;
        let place_holder_id = content.place_holder_id;
        let is_temporary = content.is_temporary();
        if is_temporary {
            content = self.install_content_info(info, place_holder_id);
        }

        let result = storage.place_holder_path(place_holder_id).and_then(|path| {
            let mut meta = self.read_install_content_meta(&path, &content, source_version)?;
            if self.storage_id() == StorageId::BUILT_IN_SYSTEM {
                InstallContentMetaWriter::new(&mut meta)?
                    .set_storage_id(StorageId::BUILT_IN_SYSTEM);
            }
            let key = InstallContentMetaReader::new(&meta)?.key();
            if expected_key.is_some_and(|expected| !is_expected_key(expected, key)) {
                return Err(ncm::UNEXPECTED_CONTENT_META_PREPARED);
            }
            self.data.lock().push(&meta)
        });
        if result.is_err() || is_temporary {
            let _ = storage.delete_place_holder(place_holder_id);
        }
        result
    }

    /// Adds a content meta that is in memory already. `size` belongs to the content that has it.
    #[doc(alias = "PrepareContentMeta")]
    pub fn add_content_meta(
        &self,
        data: &[u8],
        content_id: ContentId,
        size: i64,
        meta_type: ContentMetaType,
    ) -> Result {
        let content = ContentInfo::new(
            content_id,
            size as u64,
            ContentInfo::DEFAULT_ATTRIBUTES,
            ContentType::META,
            0,
        );
        let meta = PackagedContentMetaReader::new(data)?
            .to_install_content_meta(&InstallContentInfo::new(content, meta_type))?;
        self.data.lock().push(&meta)
    }

    #[doc(alias = "GetInstallContentMetaDataFromPath")]
    fn read_install_content_meta(
        &self,
        path: &Path,
        content: &InstallContentInfo,
        source_version: Option<u32>,
    ) -> Result<Vec<u8>> {
        let (data, attributes) =
            try_read_content_meta(&*self.platform, path, MetaPart::WithoutExtendedData)?;
        let reader = PackagedContentMetaReader::new(&data)?;
        let Some(source_version) = source_version else {
            return reader.to_install_content_meta(content);
        };
        let mut extended_data = PatchMetaExtendedDataReader::new(ExtendedDataFile::open(
            &*self.platform,
            path,
            attributes,
            data.len() as u64,
        )?)?;
        reader.to_fragment_only_install_content_meta(content, &mut extended_data, source_version)
    }

    /// Adds what the system updates of the installation consist of.
    pub fn prepare_system_update_dependency(&self) -> Result {
        let result = self.try_prepare_system_update_dependency();
        if result.is_err() {
            let _ = self.cleanup();
        }
        result
    }

    fn try_prepare_system_update_dependency(&self) -> Result {
        for data in self.content_metas() {
            for info in self.system_update_content_metas(&data?)? {
                if self.has_room_for(&info) {
                    self.prepare_content_meta_if_latest(info.key())?;
                }
            }
        }
        Ok(())
    }

    /// Returns whether a console with this configuration gets a content meta.
    fn has_room_for(&self, info: &ContentMetaInfo) -> bool {
        !info
            .attributes
            .contains(ContentMetaAttributes::INCLUDES_EX_FAT_DRIVER)
            || self
                .config()
                .contains(InstallConfig::REQUIRES_EX_FAT_DRIVER)
    }

    fn prepare_content_meta_if_latest(&self, key: ContentMetaKey) -> Result {
        if !self.source.is_wanted(self, key)? {
            return Ok(());
        }
        let info = self.source.content_meta_info(key)?;
        self.prepare_content_meta(&info, Some(key), None)
    }

    /// Returns whether all storages of the installation only have older versions or none.
    pub fn is_newer_than_installed(&self, key: ContentMetaKey) -> Result<bool> {
        for &storage_id in storage_list(self.storage_id()) {
            let Ok(database) = self.manager().open_content_meta_database(storage_id) else {
                continue;
            };
            match database.latest_content_meta_key(key.id) {
                Ok(latest) if latest.version >= key.version => return Ok(false),
                Ok(_) => {}
                Err(error) if error.code() == ncm::CONTENT_META_NOT_FOUND => {}
                Err(error) => return Err(error),
            }
        }
        Ok(true)
    }

    /// Returns what a system update consists of, and nothing for other content metas.
    #[doc(alias = "ReadContentMetaInfoList")]
    fn system_update_content_metas(&self, content_meta: &[u8]) -> Result<Vec<ContentMetaInfo>> {
        let reader = InstallContentMetaReader::new(content_meta)?;
        if reader.key().content_type != ContentMetaType::SYSTEM_UPDATE {
            return Ok(Vec::new());
        }
        let content = reader
            .content_by_type(ContentType::META)
            .ok_or(ncm::CONTENT_INFO_NOT_FOUND)?;
        let info = self.source.content_meta_info(reader.key())?;
        let storage = self
            .manager()
            .open_content_storage(StorageId::BUILT_IN_SYSTEM)?;
        let place_holder_id = self
            .write_content_meta_to_place_holder(&*storage, &info, Some(true))?
            .place_holder_id;
        let list = storage.place_holder_path(place_holder_id).and_then(|path| {
            read_variation_content_metas(
                &*self.platform,
                &path,
                content.info.attributes(),
                self.options.firmware_variation_id,
            )
        });
        let _ = storage.delete_place_holder(place_holder_id);
        list
    }

    /// Finds out whether the console can use a system update without a restart.
    #[doc(alias = "GetSystemUpdateTaskApplyInfo")]
    pub fn system_update_task_apply_info(&self) -> Result<SystemUpdateTaskApplyInfo> {
        let database = self
            .manager()
            .open_content_meta_database(StorageId::BUILT_IN_SYSTEM)?;
        for data in self.content_metas() {
            for info in self.system_update_content_metas(&data?)? {
                let is_installed = match database.latest_content_meta_key(info.id) {
                    Ok(latest) => info.version <= latest.version,
                    Err(error) if error.code() == ncm::CONTENT_META_NOT_FOUND => false,
                    Err(error) => return Err(error),
                };
                if self.has_room_for(&info)
                    && !is_installed
                    && !info.attributes.contains(ContentMetaAttributes::REBOOTLESS)
                {
                    return Ok(SystemUpdateTaskApplyInfo::REQUIRE_REBOOT);
                }
            }
        }
        Ok(SystemUpdateTaskApplyInfo::REQUIRE_NO_REBOOT)
    }

    /// Returns the path of a content that is not committed yet.
    pub fn prepared_place_holder_path(
        &self,
        id: u64,
        meta_type: ContentMetaType,
        content_type: ContentType,
    ) -> Result<Path> {
        let mut found = None;
        for data in self.content_metas() {
            let data = data?;
            let reader = InstallContentMetaReader::new(&data)?;
            let key = reader.key();
            if key.id == id
                && key.content_type == meta_type
                && let Some(content) = reader
                    .contents()
                    .find(|content| content.content_type() == content_type)
            {
                found = Some((content.storage_id, content.place_holder_id));
            }
        }
        let (storage_id, place_holder_id) = found.ok_or(ncm::PLACE_HOLDER_NOT_FOUND)?;
        self.manager()
            .open_content_storage(storage_id)?
            .place_holder_path(place_holder_id)
    }

    /// Returns the space that the installation needs for contents without a placeholder.
    pub fn calculate_required_size(&self) -> Result<i64> {
        let mut size = 0;
        for data in self.content_metas() {
            size += InstallContentMetaReader::new(&data?)?
                .contents()
                .filter(|content| content.install_state == InstallState::NOT_PREPARED)
                .map(|content| calculate_required_size(content.size() as i64, MAX_CLUSTER_SIZE))
                .sum::<i64>();
        }
        Ok(size)
    }

    /// Skips `offset` keys, and writes those after them. Returns how many.
    pub fn list_content_meta_key(
        &self,
        keys: &mut [StorageContentMetaKey],
        offset: usize,
        filter: ListContentMetaKeyFilter,
    ) -> Result<usize> {
        let mut skipped = 0;
        let mut written = 0;
        for data in self.content_metas() {
            if written == keys.len() {
                break;
            }
            let data = data?;
            let reader = InstallContentMetaReader::new(&data)?;
            let is_committed = reader.header().committed != 0;
            let is_wanted = match filter {
                ListContentMetaKeyFilter::ALL => true,
                ListContentMetaKeyFilter::COMMITTED => is_committed,
                ListContentMetaKeyFilter::NOT_COMMITTED => !is_committed,
                _ => false,
            };
            if !is_wanted {
                continue;
            }
            if skipped < offset {
                skipped += 1;
                continue;
            }
            keys[written] = storage_key(&reader);
            written += 1;
        }
        Ok(written)
    }

    /// Looks at as many content metas as there is room for, and writes the keys of those that
    /// belong to an application.
    pub fn list_application_content_meta_key(
        &self,
        keys: &mut [ApplicationContentMetaKey],
        offset: usize,
    ) -> Result<usize> {
        let mut written = 0;
        for index in (offset..self.count()).take(keys.len()) {
            let data = self.content_meta(index)?;
            let reader = InstallContentMetaReader::new(&data)?;
            if let Some(application_id) = reader.application_id() {
                keys[written] = ApplicationContentMetaKey {
                    key: reader.key(),
                    application_id,
                };
                written += 1;
            }
        }
        Ok(written)
    }

    /// Returns the size of all placeholders in a storage that belong to a key.
    pub fn calculate_contents_size(
        &self,
        key: ContentMetaKey,
        storage_id: StorageId,
    ) -> Result<i64> {
        let storage = self.manager().open_content_storage(storage_id)?;
        for data in self.content_metas() {
            let data = data?;
            let reader = InstallContentMetaReader::new(&data)?;
            if reader.key() == key && (!storage_id.is_unique() || reader.storage_id() == storage_id)
            {
                return place_holders_size(&*storage, &reader);
            }
        }
        Ok(0)
    }

    /// Lists the space that each content meta takes, from `offset` on. Returns how many.
    pub fn list_occupied_size(
        &self,
        sizes: &mut [InstallTaskOccupiedSize],
        offset: usize,
    ) -> Result<usize> {
        let mut written = 0;
        for (target, index) in sizes.iter_mut().zip(offset..self.count()) {
            let data = self.content_meta(index)?;
            let reader = InstallContentMetaReader::new(&data)?;
            let is_prepared =
                |content: InstallContentInfo| content.install_state != InstallState::NOT_PREPARED;
            let size = if reader.contents().any(is_prepared) {
                match self.manager().open_content_storage(reader.storage_id()) {
                    Ok(storage) => place_holders_size(&*storage, &reader)?,
                    Err(error) if ncm::CONTENT_STORAGE_NOT_ACTIVE.contains(error) => 0,
                    Err(error) => return Err(error),
                }
            } else {
                0
            };
            *target = InstallTaskOccupiedSize {
                key: reader.key(),
                size,
                storage_id: reader.storage_id(),
                ..Default::default()
            };
            written += 1;
        }
        Ok(written)
    }

    pub fn includes_ex_fat_driver(&self) -> Result<bool> {
        for data in self.content_metas() {
            let data = data?;
            let attributes = InstallContentMetaReader::new(&data)?.header().attributes;
            if attributes.contains(ContentMetaAttributes::INCLUDES_EX_FAT_DRIVER) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Returns the largest result, or zero if no content meta has one.
    fn find_max(&self, f: impl Fn(&InstallContentMetaReader<'_>) -> Option<u32>) -> Result<u32> {
        let mut max = 0;
        for data in self.content_metas() {
            let data = data?;
            max = max.max(f(&InstallContentMetaReader::new(&data)?).unwrap_or(0));
        }
        Ok(max)
    }

    /// Returns the version of the application that the add-on contents need.
    pub fn find_max_required_application_version(&self) -> Result<u32> {
        self.find_max(|reader| {
            (reader.key().content_type == ContentMetaType::ADD_ON_CONTENT).then(|| {
                reader
                    .extended_header::<AddOnContentMetaExtendedHeader>()
                    .required_application_version
            })
        })
    }

    pub fn find_max_required_system_version(&self) -> Result<u32> {
        self.find_max(|reader| match reader.key().content_type {
            ContentMetaType::APPLICATION => Some(
                reader
                    .extended_header::<ApplicationMetaExtendedHeader>()
                    .required_system_version,
            ),
            ContentMetaType::PATCH => Some(
                reader
                    .extended_header::<PatchMetaExtendedHeader>()
                    .required_system_version,
            ),
            _ => None,
        })
    }

    /// Lists the tickets that the contents of a key need. All of them are at offset zero.
    #[doc(alias = "ListRightsIdsByInstallContentMeta")]
    pub fn list_rights_ids(
        &self,
        rights_ids: &mut [RightsId],
        key: ContentMetaKey,
        offset: i32,
    ) -> Result<usize> {
        for data in self.content_metas() {
            let data = data?;
            let reader = InstallContentMetaReader::new(&data)?;
            if reader.key() != key {
                continue;
            }
            if offset > 0 || reader.header().committed != 0 {
                return Ok(0);
            }
            let mut found = Vec::new();
            for content in reader.contents() {
                if content.content_type() == ContentType::META
                    || content.install_state == InstallState::INSTALLED
                {
                    continue;
                }
                let rights_id = self
                    .manager()
                    .open_content_storage(content.storage_id)?
                    .rights_id_from_place_holder_id(
                        content.place_holder_id,
                        content.info.attributes(),
                    )?;
                if rights_id.id != ams_fs::RightsId::default() {
                    found.push(rights_id);
                }
            }
            found.sort_unstable();
            found.dedup();
            return match rights_ids.get_mut(..found.len()) {
                Some(rights_ids) => {
                    rights_ids.copy_from_slice(&found);
                    Ok(found.len())
                }
                None => Err(ncm::BUFFER_INSUFFICIENT),
            };
        }
        Err(ncm::CONTENT_META_NOT_FOUND)
    }
}

impl<S: fmt::Debug> fmt::Debug for InstallTask<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InstallTask")
            .field("source", &self.source)
            .field("options", &self.options)
            .field("progress", &*self.shared.progress.lock())
            .finish_non_exhaustive()
    }
}

fn storage_key(reader: &InstallContentMetaReader<'_>) -> StorageContentMetaKey {
    StorageContentMetaKey::new(reader.key(), reader.storage_id())
}

/// Returns the size of all placeholders that exist.
fn place_holders_size(
    storage: &dyn ContentStorage,
    reader: &InstallContentMetaReader<'_>,
) -> Result<i64> {
    let mut size = 0;
    for content in reader.contents() {
        if content.install_state != InstallState::NOT_PREPARED
            && storage.has_place_holder(content.place_holder_id)?
        {
            size += content.size() as i64;
        }
    }
    Ok(size)
}

/// Compares everything but the type of the installation.
fn is_expected_key(expected: ContentMetaKey, key: ContentMetaKey) -> bool {
    (expected.id, expected.version, expected.content_type)
        == (key.id, key.version, key.content_type)
}

/// The extended data of a content meta in a file. They can be large, so only a piece is in memory.
#[doc(alias("FileMapperFile", "ExtendedDataMapperBase", "MultiCacheReadonlyMapper"))]
struct ExtendedDataFile {
    file: Box<dyn File>,
    /// Where the extended data start.
    start: u64,
    cache: Vec<u8>,
    cache_offset: u64,
}

impl ExtendedDataFile {
    const CACHE_SIZE: usize = 0x1000;

    fn open(
        platform: &dyn Platform,
        path: &Path,
        attributes: ContentAttributes,
        start: u64,
    ) -> Result<Self> {
        let file_system = platform.open_content_meta(path, attributes)?;
        let path = find_meta_file(&file_system)?;
        Ok(Self {
            file: file_system.open_file(path.as_path(), OpenMode::READ)?,
            start,
            cache: Vec::new(),
            cache_offset: 0,
        })
    }

    fn cached(&self, offset: u64, size: usize) -> Option<&[u8]> {
        let start = usize::try_from(offset.checked_sub(self.cache_offset)?).ok()?;
        self.cache.get(start..)?.get(..size)
    }
}

impl ExtendedDataSource for ExtendedDataFile {
    fn read(&mut self, offset: u64, buffer: &mut [u8]) -> Result {
        let offset = offset
            .checked_add(self.start)
            .and_then(|offset| i64::try_from(offset).ok())
            .ok_or(ncm::MAPPER_INVALID_ARGUMENT)?;
        if buffer.len() > Self::CACHE_SIZE {
            return self.file.read_exact(offset, buffer);
        }
        if self.cached(offset as u64, buffer.len()).is_none() {
            let mut cache = ams_fs::try_buffer(Self::CACHE_SIZE, ncm::ALLOCATION_FAILED)?;
            let size = self
                .file
                .read(offset, &mut cache, ams_fs::ReadOption::empty())?;
            cache.truncate(size);
            self.cache = cache;
            self.cache_offset = offset as u64;
        }
        let data = self
            .cached(offset as u64, buffer.len())
            .ok_or(ncm::MAPPER_INVALID_ARGUMENT)?;
        buffer.copy_from_slice(data);
        Ok(())
    }
}
