// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! A console with a real content manager, whose storages are in memory and can fail.

#![allow(dead_code, reason = "no test uses all of it")]

#[path = "../../../ams-fssystem/tests/common/mod.rs"]
pub mod archive;
#[path = "../../../ams-ncm/tests/common/mod.rs"]
pub mod contents;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use ams_crypto::sha256;
use ams_fs::{
    BisPartitionId, ContentStorageId, FileSystem, MemoryStorage, OperationId, PathBuf, Storage,
};
use ams_fs_mock::MockFileSystem;
use ams_fssrv::StorageOnNcaCreator;
use ams_fssystem::{NcaContentType, NcaFsHeader};
use ams_ncm::meta::{Digest, PackagedContentInfo, SystemUpdateMetaExtendedHeader};
use ams_ncm::{
    ContentInfo, ContentManager, ContentManagerConfig, ContentMetaAttributes, ContentMetaHeaps,
    ContentMetaInfo, LocalContentManager,
};
use ams_ncm_types::{
    ContentId, ContentMetaKey, ContentMetaType, ContentType, StorageId, SystemDataId,
    SystemUpdateId,
};
use ams_nim::{INetworkInstallManager, NetworkInstallManager, SystemUpdateTaskId};
use ams_os::memory::{MemoryBlock, TransferMemory};
use ams_os::set_target_firmware;
use ams_results::{Error, Result, fs};
use ams_settings::{PlatformRegion, SettingsItemKey, SettingsName, SystemSettings};
use ams_sf::*;
use ams_sm_mock::spawn;
use ams_smc::HardwareType;
use ams_svc::MemoryPermission;
use ams_sysupdater::{Console, ISystemUpdateInterface, SystemUpdateService};
use archive::{Archive, add_sha256, encrypt_ctr};
use bytemuck::Zeroable;
use contents::files::MemoryFileSystem;
use contents::platform::TestPlatform;
use contents::{PackagedMeta, meta_heap};

pub const UPDATE_ID: SystemUpdateId = SystemUpdateId(0x0100_0000_0000_0816);
pub const PROGRAM_ID: u64 = 0x0100_0000_0000_0023;
/// Where the update is on the SD card.
pub const PACKAGE: &str = "/update files";

const BOOT0: BisPartitionId = BisPartitionId::BOOT_PARTITION_1_ROOT;
const BOOT1: BisPartitionId = BisPartitionId::BOOT_PARTITION_2_ROOT;
const PACKAGE2: [BisPartitionId; 4] = [
    BisPartitionId::BOOT_CONFIG_AND_PACKAGE_2_PART_1,
    BisPartitionId::BOOT_CONFIG_AND_PACKAGE_2_PART_2,
    BisPartitionId::BOOT_CONFIG_AND_PACKAGE_2_PART_3,
    BisPartitionId::BOOT_CONFIG_AND_PACKAGE_2_PART_4,
];
const VERIFICATION_FLAGS: i64 = 0xF_C000;

/// Fails after a number of changes.
#[derive(Default)]
pub struct Budget(Mutex<Option<(usize, Error)>>);

impl Budget {
    pub fn set(&self, count: usize, error: Error) {
        *self.0.lock().unwrap() = Some((count, error));
    }

    pub fn stop(&self) {
        *self.0.lock().unwrap() = None;
    }

    fn spend(&self) -> Result {
        match &mut *self.0.lock().unwrap() {
            Some((0, error)) => return Err(*error),
            Some((left, _)) => *left -= 1,
            None => {}
        }
        Ok(())
    }
}

struct Partition {
    bytes: Arc<MemoryStorage<Vec<u8>>>,
    budget: Arc<Budget>,
}

impl Storage for Partition {
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        self.bytes.read(offset, buffer)
    }

    fn write(&self, offset: i64, buffer: &[u8]) -> Result {
        self.budget.spend()?;
        self.bytes.write(offset, buffer)
    }

    fn flush(&self) -> Result {
        unreachable!()
    }

    fn set_size(&self, _size: i64) -> Result {
        unreachable!()
    }

    fn size(&self) -> Result<i64> {
        self.bytes.size()
    }

    fn operate_range(&self, _: &mut [u8], _: OperationId, _: i64, _: i64, _: &[u8]) -> Result {
        unreachable!()
    }
}

/// The downloads of system updates.
#[derive(Default)]
pub struct Downloads {
    pub tasks: Mutex<Vec<SystemUpdateTaskId>>,
    pub error: Mutex<Option<Error>>,
}

pub struct DownloadService(pub Arc<Downloads>);

impl INetworkInstallManager for DownloadService {
    fn destroy_system_update_task(&self, id: SystemUpdateTaskId) -> Result {
        if let Some(error) = *self.0.error.lock().unwrap() {
            return Err(error);
        }
        self.0.tasks.lock().unwrap().retain(|task| *task != id);
        Ok(())
    }

    fn list_system_update_task(&self, mut ids: OutArray<'_, SystemUpdateTaskId>) -> Result<i32> {
        Ok(ids.copy_from(&self.0.tasks.lock().unwrap()) as i32)
    }
}

interface! {
    pub trait ISettings(0) => SettingsClient {
        [38] fn get_settings_item_value(
            &self,
            name: InStruct<'_, SettingsName>,
            key: InStruct<'_, SettingsItemKey>,
            value: OutBuffer<'_>,
        ) -> Result<u64>;
        [183] fn get_platform_region(&self) -> Result<PlatformRegion>;
    }
}

pub struct Settings(pub PlatformRegion);

impl ISettings for Settings {
    fn get_settings_item_value(
        &self,
        name: InStruct<'_, SettingsName>,
        key: InStruct<'_, SettingsItemKey>,
        mut value: OutBuffer<'_>,
    ) -> Result<u64> {
        assert_eq!(name.read(), SettingsName::new("ns.systemupdate"));
        let variation = match key.read() {
            key if key == SettingsItemKey::new("firmware_variation") => 1,
            key if key == SettingsItemKey::new("t_firmware_variation") => 2,
            key => panic!("{key:?}"),
        };
        assert_eq!(value.len(), 1);
        value.copy_from(&[variation]);
        Ok(1)
    }

    fn get_platform_region(&self) -> Result<PlatformRegion> {
        Ok(self.0)
    }
}

/// Serves an object until the end of the test, with a pointer buffer as large as the one of the
/// service.
pub fn serve<I: ?Sized + Interface<Protocol = Cmif>>(object: Box<I>) -> Session {
    let server = Box::leak(Box::new(ServerManager::<1, 4, 0x400>::new()));
    let object = Object::from_static(Box::leak(object));
    let session = server.connect(object).unwrap();
    std::mem::forget(spawn(|| server.run()));
    Session::new(session).unwrap()
}

pub struct TestConsole {
    platform: Arc<TestPlatform>,
    pub manager: Arc<LocalContentManager>,
    pub sd_card: MemoryFileSystem,
    pub sd_card_error: Mutex<Option<Error>>,
    pub system_contents_error: Mutex<Option<Error>>,
    pub downloads: Arc<Downloads>,
    network_install_manager: NetworkInstallManager,
    settings: SystemSettings,
    partitions: BTreeMap<u32, Arc<MemoryStorage<Vec<u8>>>>,
    pub partition_budget: Arc<Budget>,
}

impl TestConsole {
    pub fn new(region: PlatformRegion) -> Self {
        archive::initialize_pool();
        set_target_firmware(TargetFirmware::V9_0_0);
        let platform = Arc::new(TestPlatform::default());
        let heaps = ContentMetaHeaps {
            system: meta_heap(0x8_0000),
            game_card: meta_heap(0x8_0000),
            sd_and_user: meta_heap(0x8_0000),
            heap_state: contents::platform::heap_state,
        };
        let config = ContentManagerConfig::default();
        let manager = LocalContentManager::new(platform.clone(), heaps, &config).unwrap();
        let sd_card = platform.console.lock().unwrap().sd_card.clone();
        sd_card.create_directories(PACKAGE);

        let partition = |size| Arc::new(MemoryStorage::new(vec![0; size]));
        let mut partitions = BTreeMap::from([
            (BOOT0.0, partition(0x20_0000)),
            (BOOT1.0, partition(0x8_0000)),
        ]);
        partitions.extend(PACKAGE2.map(|id| (id.0, partition(0x1_0000))));
        let downloads = Arc::<Downloads>::default();
        Self {
            platform,
            manager: Arc::new(manager),
            sd_card,
            sd_card_error: Mutex::default(),
            system_contents_error: Mutex::default(),
            network_install_manager: serve::<dyn INetworkInstallManager>(Box::new(
                DownloadService(downloads.clone()),
            ))
            .into(),
            downloads,
            settings: SystemSettings::from_session(serve::<dyn ISettings>(Box::new(Settings(
                region,
            )))),
            partitions,
            partition_budget: Arc::default(),
        }
    }

    pub fn system_contents(&self) -> MemoryFileSystem {
        let mut console = self.platform.console.lock().unwrap();
        console.contents(ContentStorageId::SYSTEM)
    }

    /// Returns the installed contents of the system with their versions.
    pub fn installed(&self) -> Vec<(u64, u32)> {
        let id = StorageId::BUILT_IN_SYSTEM;
        let database = self.manager.open_content_meta_database(id).unwrap();
        let mut keys = [ContentMetaKey::default(); 16];
        let count = database.list_all(&mut keys).unwrap().written;
        keys[..count]
            .iter()
            .map(|key| (key.id, key.version))
            .collect()
    }

    /// Returns whether the system will check the images for the normal start and the safe mode.
    pub fn verification_flags(&self) -> [bool; 2] {
        let mut flags = [0; 2];
        let boot0 = &self.partitions[&BOOT0.0];
        boot0.read(VERIFICATION_FLAGS, &mut flags).unwrap();
        flags.map(|flag| flag != 0)
    }

    /// Returns the versions of both copies of the boot configurations for a normal start and for
    /// the safe mode.
    pub fn boot_versions(&self) -> [[u8; 2]; 2] {
        [[0, 2], [1, 3]].map(|copies: [i64; 2]| {
            copies.map(|copy| {
                let mut version = [0];
                let boot0 = &self.partitions[&BOOT0.0];
                boot0.read(copy * 0x4000, &mut version).unwrap();
                version[0]
            })
        })
    }

    pub fn delete_from_package(&self, name: &str) {
        let path = PathBuf::fixed(format_args!("{PACKAGE}/{name}")).unwrap();
        self.sd_card.delete_file(path.as_path()).unwrap();
    }

    pub fn clear_package(&self) {
        let path = ams_fs::Path::from_static(PACKAGE);
        self.sd_card.clean_directory_recursively(path).unwrap();
    }

    pub fn write_to_package(&self, name: &str, data: &[u8]) {
        self.sd_card.write(&format!("{PACKAGE}/{name}"), data);
    }

    /// Adds a content to the package and returns its description.
    fn add_content(&self, data: &[u8], content_type: ContentType) -> PackagedContentInfo {
        let digest = sha256(data);
        let id = ContentId(digest[..16].try_into().unwrap());
        self.write_to_package(&format!("{id}.nca"), data);
        PackagedContentInfo {
            digest: Digest(digest),
            info: ContentInfo::new(
                id,
                data.len() as u64,
                ContentInfo::DEFAULT_ATTRIBUTES,
                content_type,
                0,
            ),
        }
    }

    /// Adds a content meta to the package and returns its ID.
    pub fn add_meta(&self, meta: &PackagedMeta) -> ContentId {
        let data = meta_archive(&meta.build());
        let id = ContentId(sha256(&data)[..16].try_into().unwrap());
        self.write_to_package(&format!("{id}.cnmt.nca"), &data);
        id
    }

    /// Adds a system update to the package.
    pub fn add_update(&self, version: u32) -> Update {
        let exfat = ContentMetaAttributes::INCLUDES_EX_FAT_DRIVER;
        let parts = [
            (PROGRAM_ID, ContentMetaType::SYSTEM_PROGRAM, None),
            (
                SystemDataId::BOOT_IMAGE_PACKAGE.0,
                ContentMetaType::BOOT_IMAGE_PACKAGE,
                None,
            ),
            (
                SystemDataId::BOOT_IMAGE_PACKAGE_SAFE.0,
                ContentMetaType::BOOT_IMAGE_PACKAGE_SAFE,
                None,
            ),
            (
                SystemDataId::BOOT_IMAGE_PACKAGE_EX_FAT.0,
                ContentMetaType::BOOT_IMAGE_PACKAGE,
                Some(exfat),
            ),
            (
                SystemDataId::BOOT_IMAGE_PACKAGE_EX_FAT_SAFE.0,
                ContentMetaType::BOOT_IMAGE_PACKAGE_SAFE,
                Some(exfat),
            ),
        ];
        let parts = parts.map(|(id, content_type, attributes)| {
            let key = ContentMetaKey::new(id, version, content_type);
            let mut meta = PackagedMeta::new(key, &[0u8; 0]);
            meta.header.attributes = attributes.unwrap_or(ContentMetaAttributes::empty());
            let data = archive::Random(id ^ u64::from(version)).bytes(0x1234);
            let content = self.add_content(&data, ContentType::DATA);
            meta.contents = vec![content];
            Part {
                info: ContentMetaInfo::new(id, version, content_type, meta.header.attributes),
                meta: self.add_meta(&meta),
                content: content.info.content_id,
            }
        });

        // The second kind of console has no boot images.
        let mut extended_data = Vec::new();
        extended_data.extend([2, 2, 1, 2].map(u32::to_le_bytes).concat());
        for variation in [
            ams_ncm::meta::FirmwareVariationInfo::new(true, 0),
            ams_ncm::meta::FirmwareVariationInfo::new(false, 1),
        ] {
            extended_data.extend(bytemuck::bytes_of(&variation));
        }
        extended_data.extend(bytemuck::bytes_of(&parts[0].info));
        let header = SystemUpdateMetaExtendedHeader {
            extended_data_size: extended_data.len() as u32,
        };
        let mut meta =
            PackagedMeta::new(ContentMetaKey::system_update(UPDATE_ID, version), &header);
        meta.content_metas = parts.iter().map(|part| part.info).collect();
        meta.extended_data = extended_data;
        Update {
            id: self.add_meta(&meta),
            meta,
            parts,
        }
    }
}

/// A content meta in the package with its only content.
pub struct Part {
    pub info: ContentMetaInfo,
    pub meta: ContentId,
    pub content: ContentId,
}

pub struct Update {
    pub id: ContentId,
    pub meta: PackagedMeta,
    pub parts: [Part; 5],
}

/// Returns an image with one file.
pub fn partition_image(name: &str, data: &[u8]) -> Vec<u8> {
    let mut image = b"PFS0".to_vec();
    image.extend(1u32.to_le_bytes());
    image.extend((name.len() as u32 + 1).to_le_bytes());
    image.extend([0; 4]);
    image.extend(0u64.to_le_bytes());
    image.extend((data.len() as u64).to_le_bytes());
    image.extend([0; 8]);
    image.extend(name.as_bytes());
    image.push(0);
    image.extend(data);
    image
}

/// Returns the archive with an image in its only section.
pub fn archive_of(content_type: NcaContentType, image: &[u8]) -> Archive {
    let mut archive = Archive::new();
    archive.header.content_type = content_type;
    let mut header = NcaFsHeader::zeroed();
    let mut section = add_sha256(&mut header, image, 0x1000);
    encrypt_ctr(&mut header, &mut section, archive.next_offset());
    archive.add_section(header, &section);
    archive
}

/// Returns the archive with a content meta.
pub fn meta_archive(content_meta: &[u8]) -> Vec<u8> {
    let image = partition_image("SystemContent.cnmt", content_meta);
    archive_of(NcaContentType::META, &image).build()
}

/// Returns the boot images of a version. Each image starts with the version.
fn boot_images(version: u32) -> MockFileSystem {
    let files = MockFileSystem::new();
    for (name, size) in [("bct", 0x4000), ("package1", 0x2345), ("package2", 0x3456)] {
        files.add(&format!("/a/{name}"), vec![version as u8; size]);
    }
    files
}

impl Console for TestConsole {
    fn content_manager(&self) -> Arc<dyn ContentManager> {
        self.manager.clone()
    }

    fn network_install_manager(&self) -> &NetworkInstallManager {
        &self.network_install_manager
    }

    fn settings(&self) -> &SystemSettings {
        &self.settings
    }

    fn open_sd_card(&self) -> Result<Arc<dyn FileSystem>> {
        match *self.sd_card_error.lock().unwrap() {
            Some(error) => Err(error),
            None => Ok(Arc::new(self.sd_card.clone())),
        }
    }

    fn open_system_contents(&self) -> Result<Arc<dyn FileSystem>> {
        match *self.system_contents_error.lock().unwrap() {
            Some(error) => Err(error),
            None => Ok(Arc::new(self.system_contents())),
        }
    }

    fn open_bis_partition(&self, id: BisPartitionId) -> Result<Box<dyn Storage>> {
        Ok(Box::new(Partition {
            bytes: self.partitions[&id.0].clone(),
            budget: self.partition_budget.clone(),
        }))
    }

    /// Opens boot images that are installed.
    fn open_system_data(&self, id: SystemDataId) -> Result<Box<dyn FileSystem>> {
        let installed = self.installed();
        let content = installed.iter().find(|(installed, _)| *installed == id.0);
        let &(_, version) = content.ok_or(fs::TARGET_NOT_FOUND)?;
        Ok(Box::new(boot_images(version)))
    }

    fn hardware_type(&self) -> HardwareType {
        HardwareType::IOWA
    }

    fn is_development(&self) -> bool {
        false
    }

    fn is_rcm_bug_patched(&self) -> bool {
        true
    }

    fn custom_public_key(&self) -> &[u8; 0x100] {
        &[0xC5; 0x100]
    }
}

pub fn creator() -> StorageOnNcaCreator {
    StorageOnNcaCreator::new(archive::configuration(), archive::buffer_manager())
}

/// Starts the service, as at the start of the console.
pub fn start(console: &Arc<TestConsole>) -> Session {
    let service = SystemUpdateService::new(console.clone(), creator());
    serve::<dyn ISystemUpdateInterface>(Box::new(service))
}

/// Lends memory to the service.
pub fn lend() -> TransferMemory {
    let memory = MemoryBlock::from_unsafe_pool(0x4000).unwrap().leak();
    TransferMemory::create(memory, MemoryPermission::NONE).unwrap()
}
