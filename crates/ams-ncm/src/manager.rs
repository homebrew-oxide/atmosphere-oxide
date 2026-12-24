// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The content manager behind the service.

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;

use ams_fs::{
    BisPartitionId, ContentStorageId, CreateOption, FileSystem, OpenMode, Path, SaveDataFlags,
    SaveDataId, SaveDataSpaceId, WriteOption, try_buffer,
};
use ams_ncm_types::StorageId;
use ams_os::{Mutex, target_firmware};
use ams_results::{Error, Result, fs, ncm};
use ams_sf::TargetFirmware;

use crate::database::{ContentMetaStore, IntegratedContentMetaDatabase, LocalContentMetaDatabase};
use crate::storage::{
    ContentLayout, HostContentStorage, IntegratedContentStorage, PlaceHolderLayout,
    ReadOnlyContentStorage, RegisteredHostContent, WritableContentStorage,
};
use crate::{
    ContentManager, ContentMetaDatabase, ContentMetaDatabaseBuilder, ContentMetaHeap, ContentRoot,
    ContentStorage, MemoryReport, MemoryResourceState, Platform, RightsIdCache,
};

/// Save data of the system with a database.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SystemSaveDataInfo {
    pub id: SaveDataId,
    pub space_id: SaveDataSpaceId,
    /// The size of the data, and also of the journal.
    pub size: i64,
    pub flags: SaveDataFlags,
}

#[doc(alias = "BuiltInSystemSystemSaveDataInfo")]
const SYSTEM_SAVE_DATA: SystemSaveDataInfo = SystemSaveDataInfo {
    id: 0x8000_0000_0000_0120,
    space_id: SaveDataSpaceId::SYSTEM,
    size: 0x6_c000,
    flags: SaveDataFlags::KEEP_AFTER_RESETTING_SYSTEM_SAVE_DATA
        .union(SaveDataFlags::KEEP_AFTER_REFURBISHMENT),
};

#[doc(alias = "BuiltInUserSystemSaveDataInfo")]
const USER_SAVE_DATA: SystemSaveDataInfo = SystemSaveDataInfo {
    id: 0x8000_0000_0000_0121,
    space_id: SaveDataSpaceId::SYSTEM,
    size: 0x29_e000,
    flags: SaveDataFlags::empty(),
};

#[doc(alias = "SdCardSystemSaveDataInfo")]
const SD_CARD_SAVE_DATA: SystemSaveDataInfo = SystemSaveDataInfo {
    id: 0x8000_0000_0000_0124,
    space_id: SaveDataSpaceId::SD_SYSTEM,
    size: 0xa0_8000,
    flags: SaveDataFlags::empty(),
};

const SAVE_DATA_DIRECTORY: Path<'static> = Path::from_static("/meta");
const SAVE_DATA_FILE: Path<'static> = Path::from_static("/meta/imkvdb.arc");
/// The database that a system update brings with it.
const PARTITION_FILE: Path<'static> = Path::from_static("/cnmtdb.arc");

/// The file systems that the content manager uses.
pub trait StoragePlatform: Platform {
    #[doc(alias = "MountContentStorage")]
    fn open_content_storage(&self, id: ContentStorageId) -> Result<ContentRoot>;

    /// Opens the partition of the game card with the contents.
    #[doc(alias = "MountGameCardPartition")]
    fn open_game_card(&self) -> Result<ContentRoot>;

    #[doc(alias = "MountBis")]
    fn open_partition(&self, id: BisPartitionId) -> Result<Arc<dyn FileSystem>>;

    /// Returns whether an open partition is signed and comes from the SD card.
    #[doc(alias = "IsSignedSystemPartitionOnSdCardValid")]
    fn is_signed_partition(&self, partition: &dyn FileSystem) -> bool;

    #[doc(alias = "MountSystemSaveData")]
    fn open_save_data(&self, info: &SystemSaveDataInfo) -> Result<Arc<dyn FileSystem>>;

    /// Lets save data that does not exist be an error instead of creating it.
    fn disable_auto_save_data_creation(&self);

    fn create_save_data(&self, info: &SystemSaveDataInfo, flags: SaveDataFlags) -> Result;

    fn delete_save_data(&self, info: &SystemSaveDataInfo) -> Result;

    /// Sets the flags of existing save data if they differ.
    #[doc(alias("EnsureBuiltInSystemSaveDataFlags", "SetSaveDataFlags"))]
    fn ensure_save_data_flags(&self, info: &SystemSaveDataInfo) -> Result;
}

/// The memory for the content metas.
#[derive(Clone, Copy, Debug)]
pub struct ContentMetaHeaps {
    pub system: &'static ContentMetaHeap,
    pub game_card: &'static ContentMetaHeap,
    pub sd_and_user: &'static ContentMetaHeap,
    /// Returns the state of the heap that everything else uses.
    #[doc(alias = "GetHeapState")]
    pub heap_state: fn() -> MemoryResourceState,
}

/// Where the database of the system comes from when there is none, and other settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ContentManagerConfig {
    /// Builds the database of the system. Before 4.0.0 this always happens.
    pub build_system_database: bool,
    #[doc(alias = "import_database_from_system_on_sd")]
    pub import_database_from_sd_card: bool,
    /// Combines the contents of both partitions with system contents.
    pub enable_integrated_system_content: bool,
}

impl ContentManagerConfig {
    #[doc(alias = "HasAnyConfig")]
    pub fn has_any(&self) -> bool {
        self.should_build_database()
            || self.import_database_from_sd_card
            || self.enable_integrated_system_content
    }

    fn should_build_database(&self) -> bool {
        target_firmware() < TargetFirmware::V4_0_0 || self.build_system_database
    }
}

#[derive(Clone, Copy)]
#[doc(alias = "ContentStorageConfig")]
struct PartConfig {
    id: ContentStorageId,
    skip_verify_and_create: bool,
    skip_activate: bool,
}

const fn normal(id: ContentStorageId) -> PartConfig {
    PartConfig {
        id,
        skip_verify_and_create: false,
        skip_activate: false,
    }
}

const SYSTEM: PartConfig = normal(ContentStorageId::SYSTEM);
const USER: PartConfig = normal(ContentStorageId::USER);
const SD_CARD: PartConfig = normal(ContentStorageId::SD_CARD);

const INTEGRATED_SYSTEM: [PartConfig; 2] = [
    PartConfig {
        id: ContentStorageId::SYSTEM,
        skip_verify_and_create: true,
        skip_activate: true,
    },
    PartConfig {
        id: ContentStorageId::SYSTEM_0,
        skip_verify_and_create: true,
        skip_activate: false,
    },
];

struct ActiveStorage {
    interface: Arc<dyn ContentStorage>,
    /// Contents on a computer have none.
    root: Option<ContentRoot>,
}

struct ActiveDatabase {
    interface: Arc<dyn ContentMetaDatabase>,
    save_data: Option<Arc<dyn FileSystem>>,
}

/// The contents on one partition or device.
#[doc(alias("ContentStorageRoot", "ContentMetaDatabaseRoot"))]
struct Part {
    /// Game cards and computers have none.
    config: Option<PartConfig>,
    storage: Option<ActiveStorage>,
    database: Option<ActiveDatabase>,
}

impl Part {
    fn skips_activation(&self) -> bool {
        self.config.is_some_and(|config| config.skip_activate)
    }
}

/// Everything that one [`StorageId`] stands for.
#[doc(alias(
    "IntegratedContentStorageConfig",
    "IntegratedContentStorageRoot",
    "IntegratedContentMetaDatabaseRoot"
))]
struct Group {
    storage_id: StorageId,
    is_integrated: bool,
    parts: Vec<Part>,
    integrated_storage: Option<Arc<IntegratedContentStorage>>,
    integrated_database: Option<Arc<IntegratedContentMetaDatabase>>,
}

impl Group {
    fn new(storage_id: StorageId, is_integrated: bool, configs: &[PartConfig]) -> Self {
        let part = |config| Part {
            config,
            storage: None,
            database: None,
        };
        let parts = if configs.is_empty() {
            alloc::vec![part(None)]
        } else {
            configs.iter().map(|config| part(Some(*config))).collect()
        };
        Self {
            storage_id,
            is_integrated,
            parts,
            integrated_storage: None,
            integrated_database: None,
        }
    }

    #[doc(alias = "InitializeContentMetaDatabaseRoot")]
    fn save_data(&self, part: &Part) -> Option<&'static SystemSaveDataInfo> {
        match self.storage_id {
            StorageId::BUILT_IN_SYSTEM => match part.config {
                Some(config)
                    if config.id != ContentStorageId::SYSTEM || config.skip_verify_and_create =>
                {
                    None
                }
                _ => Some(&SYSTEM_SAVE_DATA),
            },
            StorageId::BUILT_IN_USER => Some(&USER_SAVE_DATA),
            StorageId::SD_CARD => Some(&SD_CARD_SAVE_DATA),
            _ => None,
        }
    }

    /// Returns how many content metas the database can have.
    #[doc(alias("SystemMaxContentMetaCount", "GameCardMaxContentMetaCount"))]
    #[doc(alias("UserMaxContentMetaCount", "SdCardMaxContentMetaCount"))]
    #[doc(alias = "HostMaxContentMetaCount")]
    const fn capacity(&self) -> usize {
        match self.storage_id {
            StorageId::BUILT_IN_USER | StorageId::SD_CARD => 0x2000,
            _ => 0x800,
        }
    }

    /// Returns the content storages that can be created and checked, and their parts.
    fn storages(&self) -> impl Iterator<Item = (ContentStorageId, &Part)> {
        self.parts
            .iter()
            .filter_map(|part| Some((part.config?, part)))
            .filter(|(config, _)| !config.skip_verify_and_create)
            .map(|(config, part)| (config.id, part))
    }

    fn find_part(&self, id: ContentStorageId) -> Option<usize> {
        self.parts
            .iter()
            .position(|part| part.config.is_some_and(|config| config.id == id))
    }
}

/// Everything that a request needs besides the storage.
struct Context {
    platform: Arc<dyn StoragePlatform>,
    heaps: ContentMetaHeaps,
    rights_ids: Arc<RightsIdCache>,
    host_contents: Arc<RegisteredHostContent>,
}

impl Context {
    const fn heap(&self, storage_id: StorageId) -> &'static ContentMetaHeap {
        match storage_id {
            StorageId::BUILT_IN_SYSTEM => self.heaps.system,
            StorageId::GAME_CARD => self.heaps.game_card,
            _ => self.heaps.sd_and_user,
        }
    }

    fn platform(&self) -> Arc<dyn Platform> {
        self.platform.clone()
    }

    fn create_storage(&self, group: &Group) -> Result {
        for (id, part) in group.storages() {
            let root = self.platform.open_content_storage(id)?;
            if part.storage.is_some() {
                return Err(fs::MOUNT_NAME_ALREADY_EXISTS);
            }
            WritableContentStorage::create(&root)?;
        }
        Ok(())
    }

    fn verify_storage(&self, group: &Group) -> Result {
        for (id, _) in group.storages() {
            WritableContentStorage::verify(&self.platform.open_content_storage(id)?)?;
        }
        Ok(())
    }

    fn open_storage(&self, storage_id: StorageId, part: &Part) -> Result<ActiveStorage> {
        let Some(config) = part.config else {
            return match storage_id {
                StorageId::HOST => Ok(ActiveStorage {
                    interface: Arc::new(HostContentStorage::new(
                        self.host_contents.clone(),
                        self.platform(),
                    )),
                    root: None,
                }),
                _ => {
                    let root = self.platform.open_game_card()?;
                    Ok(ActiveStorage {
                        interface: Arc::new(ReadOnlyContentStorage::new(
                            root.clone(),
                            self.platform(),
                            ContentLayout::Flat,
                        )),
                        root: Some(root),
                    })
                }
            };
        };
        let root = self.platform.open_content_storage(config.id)?;
        let (layout, place_holder_layout) = match storage_id {
            StorageId::BUILT_IN_SYSTEM => (ContentLayout::Flat, PlaceHolderLayout::Flat),
            _ => (
                ContentLayout::Fat16kCluster,
                PlaceHolderLayout::Fat16kCluster,
            ),
        };
        let storage = WritableContentStorage::open(
            root.clone(),
            self.platform(),
            layout,
            place_holder_layout,
            storage_id == StorageId::SD_CARD,
            self.rights_ids.clone(),
        )?;
        Ok(ActiveStorage {
            interface: Arc::new(storage),
            root: Some(root),
        })
    }

    fn activate_storage_part(&self, group: &mut Group, index: usize) -> Result {
        let storage = match &group.parts[index].storage {
            Some(storage) => storage.interface.clone(),
            None => {
                let storage = self.open_storage(group.storage_id, &group.parts[index])?;
                let storage = group.parts[index].storage.insert(storage);
                storage.interface.clone()
            }
        };
        if group.is_integrated {
            group
                .integrated_storage
                .get_or_insert_default()
                .add(index as u8 + 1, storage);
        }
        Ok(())
    }

    fn activate_storage(&self, group: &mut Group) -> Result {
        for index in 0..group.parts.len() {
            if !group.parts[index].skips_activation() {
                self.activate_storage_part(group, index)?;
            }
        }
        Ok(())
    }

    fn inactivate_storage(&self, group: &mut Group) -> Result {
        if let Some(storage) = &group.integrated_storage {
            storage.disable_forcibly()?;
            group.integrated_storage = None;
        }
        for part in &mut group.parts {
            if let Some(storage) = part.storage.take() {
                let _ = storage.interface.disable_forcibly();
                match storage.root {
                    Some(root) => root.close(),
                    None => self.host_contents.clear_paths(),
                }
            }
        }
        Ok(())
    }

    #[doc(alias = "EnsureAndMountSystemSaveData")]
    fn ensure_save_data(&self, info: &SystemSaveDataInfo) -> Result<Arc<dyn FileSystem>> {
        self.platform.disable_auto_save_data_creation();
        match self.platform.open_save_data(info) {
            Err(error) if error.code() == fs::TARGET_NOT_FOUND => {
                // 1.0.0 does not know the other flags.
                let known = if target_firmware() >= TargetFirmware::V2_0_0 {
                    SaveDataFlags::all()
                } else {
                    SaveDataFlags::KEEP_AFTER_RESETTING_SYSTEM_SAVE_DATA
                };
                self.platform.create_save_data(info, info.flags & known)?;
                self.platform.open_save_data(info)
            }
            result => result,
        }
    }

    fn create_database(&self, group: &Group) -> Result {
        for info in group.parts.iter().filter_map(|part| group.save_data(part)) {
            let save_data = self.ensure_save_data(info)?;
            ams_fs::ensure_directory(&save_data, SAVE_DATA_DIRECTORY)?;
            save_data.commit()?;
        }
        Ok(())
    }

    fn verify_database(&self, group: &Group) -> Result {
        for part in &group.parts {
            let Some(info) = group.save_data(part) else {
                continue;
            };
            let active = part.database.as_ref();
            let save_data = match active.and_then(|database| database.save_data.clone()) {
                Some(save_data) => save_data,
                None => self.platform.open_save_data(info)?,
            };
            if !ams_fs::has_directory(&save_data, SAVE_DATA_DIRECTORY)? {
                return Err(ncm::INVALID_CONTENT_META_DATABASE);
            }
        }
        Ok(())
    }

    fn cleanup_database(&self, group: &Group) -> Result {
        group
            .parts
            .iter()
            .filter_map(|part| group.save_data(part))
            .try_for_each(|info| self.platform.delete_save_data(info))
    }

    fn open_database(&self, group: &Group, part: &Part) -> Result<ActiveDatabase> {
        let (capacity, heap) = (group.capacity(), self.heap(group.storage_id));
        if let Some(info) = group.save_data(part) {
            let save_data = self.platform.open_save_data(info)?;
            let mut store =
                ContentMetaStore::open_in(save_data.clone(), SAVE_DATA_DIRECTORY, capacity, heap)?;
            store.load()?;
            return Ok(ActiveDatabase {
                interface: Arc::new(LocalContentMetaDatabase::new(store, save_data.clone())),
                save_data: Some(save_data),
            });
        }

        let store = match (group.storage_id, part.config) {
            (StorageId::BUILT_IN_SYSTEM, Some(config)) => {
                let partition = self.platform.open_partition(match config.id {
                    ContentStorageId::SYSTEM => BisPartitionId::SYSTEM,
                    _ => BisPartitionId::SYSTEM_0,
                })?;
                let mut store =
                    ContentMetaStore::open_read_only_in(partition, PARTITION_FILE, capacity, heap)?;
                store.load()?;
                store
            }
            _ => ContentMetaStore::new_in(capacity, heap)?,
        };
        Ok(ActiveDatabase {
            interface: Arc::new(LocalContentMetaDatabase::in_memory(store)),
            save_data: None,
        })
    }

    fn activate_database_part(&self, group: &mut Group, index: usize) -> Result {
        let database = match &group.parts[index].database {
            Some(database) => database.interface.clone(),
            None => {
                let database = self.open_database(group, &group.parts[index])?;
                let database = group.parts[index].database.insert(database);
                database.interface.clone()
            }
        };
        if group.is_integrated {
            group
                .integrated_database
                .get_or_insert_default()
                .add(index as u8 + 1, database);
        }
        Ok(())
    }

    fn activate_database(&self, group: &mut Group) -> Result {
        for index in 0..group.parts.len() {
            if !group.parts[index].skips_activation() {
                self.activate_database_part(group, index)?;
            }
        }
        Ok(())
    }

    fn storage(&self, group: &mut Group) -> Result<Arc<dyn ContentStorage>> {
        if active_storage(group).is_none() {
            check_opens_inactive(content_storage_not_active(group.storage_id))?;
            self.activate_storage(group)?;
        }
        active_storage(group).ok_or(content_storage_not_active(group.storage_id))
    }

    fn database(&self, group: &mut Group) -> Result<Arc<dyn ContentMetaDatabase>> {
        if active_database(group).is_none() {
            check_opens_inactive(content_meta_database_not_active(group.storage_id))?;
            self.activate_database(group)?;
        }
        active_database(group).ok_or(content_meta_database_not_active(group.storage_id))
    }

    #[doc(alias = "BuildContentMetaDatabaseImpl")]
    fn build_database(&self, group: &mut Group) -> Result {
        let mut build = || {
            self.activate_database(group)?;
            let database = self.database(group)?;
            let storage = self.storage(group)?;
            ContentMetaDatabaseBuilder::new(&*database, &*self.platform())
                .build_from_storage(&*storage)
        };
        let result = build();
        let _ = inactivate_database(group);
        result
    }

    /// Copies the database of the partition with system contents to the save data.
    #[doc(alias("ImportContentMetaDatabase", "ImportContentMetaDatabaseImpl"))]
    fn import_database(&self, group: &Group, from_signed_partition: bool) -> Result {
        assert!(group.storage_id == StorageId::BUILT_IN_SYSTEM);
        let index = group
            .find_part(ContentStorageId::SYSTEM)
            .ok_or(ncm::UNKNOWN_STORAGE)?;
        let info = group
            .save_data(&group.parts[index])
            .ok_or(ncm::UNKNOWN_STORAGE)?;

        let partition = self.platform.open_partition(BisPartitionId::SYSTEM)?;
        if from_signed_partition && !self.platform.is_signed_partition(&partition) {
            return Ok(());
        }
        let save_data = self.platform.open_save_data(info)?;
        ams_fs::ensure_directory(&save_data, SAVE_DATA_DIRECTORY)?;
        copy_file(&partition, PARTITION_FILE, &save_data, SAVE_DATA_FILE)?;
        save_data.commit()
    }

    /// Returns whether the database of the system is missing, broken or empty. Both happen after
    /// other versions of the system wrote the save data, which changed in 17.0.0.
    #[doc(alias = "IsNeedRebuildSystemContentMetaDatabase")]
    fn needs_new_database(&self, group: &mut Group) -> bool {
        if self.verify_database(group).is_err() || self.activate_database(group).is_err() {
            return true;
        }
        let count = self
            .database(group)
            .and_then(|database| database.list_all(&mut []));
        let _ = inactivate_database(group);
        count.is_ok_and(|count| count.total == 0)
    }

    #[doc(alias = "InitializeStorageBuiltInSystem")]
    fn initialize_system(&self, group: &mut Group, config: &ContentManagerConfig) -> Result {
        if self.verify_storage(group).is_err() {
            self.create_storage(group)?;
        }
        self.activate_storage(group)?;

        if self.needs_new_database(group) {
            let _ = self.cleanup_database(group);
            self.create_database(group)?;
            self.build_database(group)?;
        }
        if self.verify_database(group).is_err() {
            self.create_database(group)?;
            if config.should_build_database() {
                if target_firmware() < TargetFirmware::V5_0_0 {
                    self.build_database(group)?;
                } else {
                    self.import_database(group, false)?;
                }
                self.verify_database(group)?;
            } else if config.import_database_from_sd_card {
                self.import_database(group, true)?;
                self.verify_database(group)?;
            }
        }

        if target_firmware() >= TargetFirmware::V2_0_0 {
            let _ = self.platform.ensure_save_data_flags(&SYSTEM_SAVE_DATA);
        }
        self.activate_database(group)
    }
}

fn active_storage(group: &Group) -> Option<Arc<dyn ContentStorage>> {
    if group.is_integrated {
        return group.integrated_storage.clone().map(|storage| storage as _);
    }
    let storage = group.parts[0].storage.as_ref()?;
    Some(storage.interface.clone())
}

fn active_database(group: &Group) -> Option<Arc<dyn ContentMetaDatabase>> {
    if group.is_integrated {
        let database = group.integrated_database.clone();
        return database.map(|database| database as _);
    }
    let database = group.parts[0].database.as_ref()?;
    Some(database.interface.clone())
}

fn inactivate_database(group: &mut Group) -> Result {
    if let Some(database) = &group.integrated_database {
        database.disable_forcibly()?;
        group.integrated_database = None;
    }
    for part in &mut group.parts {
        if let Some(database) = part.database.take() {
            let _ = database.interface.disable_forcibly();
        }
    }
    Ok(())
}

/// 1.0.0 activates everything that a program opens. Later there is an error.
fn check_opens_inactive(error: Error) -> Result {
    if target_firmware() >= TargetFirmware::V2_0_0 {
        return Err(error);
    }
    Ok(())
}

#[doc(alias = "GetContentStorageNotActiveResult")]
const fn content_storage_not_active(storage_id: StorageId) -> Error {
    match storage_id {
        StorageId::GAME_CARD => ncm::GAME_CARD_CONTENT_STORAGE_NOT_ACTIVE,
        StorageId::BUILT_IN_SYSTEM => ncm::BUILT_IN_SYSTEM_CONTENT_STORAGE_NOT_ACTIVE,
        StorageId::BUILT_IN_USER => ncm::BUILT_IN_USER_CONTENT_STORAGE_NOT_ACTIVE,
        StorageId::SD_CARD => ncm::SD_CARD_CONTENT_STORAGE_NOT_ACTIVE,
        _ => ncm::UNKNOWN_CONTENT_STORAGE_NOT_ACTIVE,
    }
}

#[doc(alias = "GetContentMetaDatabaseNotActiveResult")]
const fn content_meta_database_not_active(storage_id: StorageId) -> Error {
    match storage_id {
        StorageId::GAME_CARD => ncm::GAME_CARD_CONTENT_META_DATABASE_NOT_ACTIVE,
        StorageId::BUILT_IN_SYSTEM => ncm::BUILT_IN_SYSTEM_CONTENT_META_DATABASE_NOT_ACTIVE,
        StorageId::BUILT_IN_USER => ncm::BUILT_IN_USER_CONTENT_META_DATABASE_NOT_ACTIVE,
        StorageId::SD_CARD => ncm::SD_CARD_CONTENT_META_DATABASE_NOT_ACTIVE,
        _ => ncm::UNKNOWN_CONTENT_META_DATABASE_NOT_ACTIVE,
    }
}

fn copy_file(
    source: &dyn FileSystem,
    source_path: Path<'_>,
    target: &dyn FileSystem,
    target_path: Path<'_>,
) -> Result {
    let source = source.open_file(source_path, OpenMode::READ)?;
    let size = source.size()?;
    target.create_file(target_path, size, CreateOption::empty())?;
    let target = target.open_file(target_path, OpenMode::WRITE)?;

    let mut buffer = try_buffer(0x1000, ncm::ALLOCATION_FAILED)?;
    let mut offset = 0;
    while offset < size {
        let length = (size - offset).min(buffer.len() as i64) as usize;
        source.read_exact(offset, &mut buffer[..length])?;
        target.write(offset, &buffer[..length], WriteOption::empty())?;
        offset += length as i64;
    }
    target.flush()
}

/// Finds all contents of the console, and keeps their databases.
#[doc(alias = "ContentManagerImpl")]
pub struct LocalContentManager {
    context: Context,
    groups: Mutex<Vec<Group>>,
}

impl LocalContentManager {
    /// Opens the contents of the system, and repairs what they need. The other storages stay
    /// inactive.
    #[doc(alias = "Initialize")]
    pub fn new(
        platform: Arc<dyn StoragePlatform>,
        heaps: ContentMetaHeaps,
        config: &ContentManagerConfig,
    ) -> Result<Self> {
        let context = Context {
            platform,
            heaps,
            rights_ids: Arc::new(RightsIdCache::new()),
            host_contents: Arc::new(RegisteredHostContent::new()),
        };
        let mut system = if config.enable_integrated_system_content {
            Group::new(StorageId::BUILT_IN_SYSTEM, true, &INTEGRATED_SYSTEM)
        } else {
            Group::new(StorageId::BUILT_IN_SYSTEM, false, &[SYSTEM])
        };
        context.initialize_system(&mut system, config)?;
        let groups = alloc::vec![
            system,
            Group::new(StorageId::BUILT_IN_USER, false, &[USER]),
            Group::new(StorageId::SD_CARD, false, &[SD_CARD]),
            Group::new(StorageId::GAME_CARD, false, &[]),
            Group::new(StorageId::HOST, false, &[]),
        ];
        Ok(Self {
            context,
            groups: Mutex::new(groups),
        })
    }

    #[doc(alias(
        "GetIntegratedContentStorageRoot",
        "GetIntegratedContentMetaDatabaseRoot"
    ))]
    fn with_group<R>(
        &self,
        storage_id: StorageId,
        f: impl FnOnce(&Context, &mut Group) -> Result<R>,
    ) -> Result<R> {
        let mut groups = self.groups.lock();
        let group = groups
            .iter_mut()
            .find(|group| group.storage_id == storage_id)
            .ok_or(ncm::UNKNOWN_STORAGE)?;
        f(&self.context, group)
    }
}

impl ContentManager for LocalContentManager {
    fn create_content_storage(&self, storage_id: StorageId) -> Result {
        self.with_group(storage_id, |context, group| context.create_storage(group))
    }

    fn create_content_meta_database(&self, storage_id: StorageId) -> Result {
        self.with_group(storage_id, |context, group| context.create_database(group))
    }

    fn verify_content_storage(&self, storage_id: StorageId) -> Result {
        self.with_group(storage_id, |context, group| context.verify_storage(group))
    }

    fn verify_content_meta_database(&self, storage_id: StorageId) -> Result {
        self.with_group(storage_id, |context, group| context.verify_database(group))
    }

    fn open_content_storage(&self, storage_id: StorageId) -> Result<Arc<dyn ContentStorage>> {
        self.with_group(storage_id, |context, group| context.storage(group))
    }

    fn open_content_meta_database(
        &self,
        storage_id: StorageId,
    ) -> Result<Arc<dyn ContentMetaDatabase>> {
        self.with_group(storage_id, |context, group| context.database(group))
    }

    fn cleanup_content_meta_database(&self, storage_id: StorageId) -> Result {
        self.with_group(storage_id, |context, group| context.cleanup_database(group))
    }

    fn activate_content_storage(&self, storage_id: StorageId) -> Result {
        self.with_group(storage_id, |context, group| context.activate_storage(group))
    }

    fn inactivate_content_storage(&self, storage_id: StorageId) -> Result {
        self.with_group(storage_id, |context, group| {
            context.inactivate_storage(group)
        })
    }

    fn activate_content_meta_database(&self, storage_id: StorageId) -> Result {
        self.with_group(storage_id, |context, group| {
            context.activate_database(group)
        })
    }

    fn inactivate_content_meta_database(&self, storage_id: StorageId) -> Result {
        self.with_group(storage_id, |_, group| inactivate_database(group))
    }

    fn invalidate_rights_id_cache(&self) -> Result {
        self.context.rights_ids.invalidate();
        Ok(())
    }

    fn memory_report(&self) -> Result<MemoryReport> {
        let heaps = &self.context.heaps;
        Ok(MemoryReport {
            system_content_meta: heaps.system.state(),
            sd_and_user_content_meta: heaps.sd_and_user.state(),
            game_card_content_meta: heaps.game_card.state(),
            heap: (heaps.heap_state)(),
        })
    }

    fn activate_fs_content_storage(&self, storage_id: ContentStorageId) -> Result {
        let mut groups = self.groups.lock();
        let (group, index) = groups
            .iter_mut()
            .find_map(|group| group.find_part(storage_id).map(|index| (group, index)))
            .ok_or(ncm::UNKNOWN_STORAGE)?;
        self.context.activate_storage_part(group, index)?;
        self.context.activate_database_part(group, index)
    }
}

impl Drop for LocalContentManager {
    fn drop(&mut self) {
        for group in self.groups.lock().iter_mut() {
            let _ = self.context.inactivate_storage(group);
            let _ = inactivate_database(group);
        }
    }
}

impl fmt::Debug for LocalContentManager {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalContentManager")
            .field("heaps", &self.context.heaps)
            .finish_non_exhaustive()
    }
}
