// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use std::sync::Arc;

use ams_crypto::sha256;
use ams_fs::{ContentStorageId, FileSystem};
use ams_ncm::install::*;
use ams_ncm::meta::*;
use ams_ncm::*;
use ams_ncm_mock::files::MemoryFileSystem;
use ams_ncm_mock::platform::{META_MAGIC, TestPlatform, heap_state, rights_id_of, text};
use ams_ncm_mock::{PackagedMeta, meta_heap};
use ams_ncm_types::{
    ApplicationContentMetaKey, ApplicationId, ContentId, ContentMetaKey, ContentMetaType,
    ContentType, PatchId, StorageContentMetaKey, StorageId, SystemUpdateId,
};
use ams_os::set_target_firmware;
use ams_results::{Error, Result, fs, ncm};
use ams_sf::TargetFirmware;
use bytemuck::{Zeroable, bytes_of};

const PACKAGE: &str = "/update";
const CONTEXT: ams_fs::Path<'static> = ams_fs::Path::from_static("/context");
const APPLICATION: ContentMetaKey = ContentMetaKey::application(ApplicationId(0x1_0000), 3);

struct Console {
    platform: Arc<TestPlatform>,
    manager: Arc<LocalContentManager>,
    /// Has the package.
    sd_card: MemoryFileSystem,
}

impl Console {
    fn new() -> Self {
        set_target_firmware(TargetFirmware::V9_0_0);
        let platform = Arc::new(TestPlatform::default());
        let heaps = ContentMetaHeaps {
            system: meta_heap(0x8_0000),
            game_card: meta_heap(0x8_0000),
            sd_and_user: meta_heap(0x28_0000),
            heap_state,
        };
        let config = ContentManagerConfig::default();
        let manager = LocalContentManager::new(platform.clone(), heaps, &config).unwrap();
        let id = StorageId::SD_CARD;
        manager.create_content_storage(id).unwrap();
        manager.create_content_meta_database(id).unwrap();
        manager.activate_content_storage(id).unwrap();
        manager.activate_content_meta_database(id).unwrap();

        let sd_card = platform.console.lock().unwrap().sd_card.clone();
        sd_card.create_directories(PACKAGE);
        Self {
            platform,
            manager: Arc::new(manager),
            sd_card,
        }
    }

    fn package(&self) -> ContentRoot {
        ContentRoot::new(
            Arc::new(self.sd_card.clone()),
            ams_fs::Path::from_static(PACKAGE),
            Path::from_static("@Sdcard:/update"),
        )
        .unwrap()
    }

    fn contents(&self, id: ContentStorageId) -> MemoryFileSystem {
        self.platform.console.lock().unwrap().contents(id)
    }

    /// Adds a content to the package.
    fn add_content(&self, data: &[u8], content_type: ContentType) -> PackagedContentInfo {
        let digest = sha256(data);
        let id = ContentId(digest[..16].try_into().unwrap());
        self.sd_card.write(&format!("{PACKAGE}/{id}.nca"), data);
        let attributes = ContentInfo::DEFAULT_ATTRIBUTES;
        PackagedContentInfo {
            digest: Digest(digest),
            info: ContentInfo::new(id, data.len() as u64, attributes, content_type, 0),
        }
    }

    /// Adds a content meta to the package. Returns its content and the size.
    fn add_meta(&self, meta: &PackagedMeta) -> (ContentId, i64) {
        let data = [META_MAGIC, &meta.build()].concat();
        let id = ContentId(sha256(&data)[..16].try_into().unwrap());
        let path = format!("{PACKAGE}/{id}.cnmt.nca");
        self.sd_card.write(&path, &data);
        (id, data.len() as i64)
    }

    /// Adds an application with a program of 1000 bytes and an icon of 10 bytes to the package.
    fn add_application(&self) -> [PackagedContentInfo; 2] {
        let header = ApplicationMetaExtendedHeader {
            patch_id: PatchId(0x1_0800),
            required_system_version: 77,
            required_application_version: 0,
        };
        let mut meta = PackagedMeta::new(APPLICATION, &header);
        let contents = [
            self.add_content(&[1; 1000], ContentType::PROGRAM),
            self.add_content(&[2; 10], ContentType::CONTROL),
        ];
        meta.contents = contents.to_vec();
        self.add_meta(&meta);
        contents
    }

    /// Installs the package with small steps.
    fn task(&self, storage_id: StorageId) -> PackageInstallTask {
        PackageInstallTask::from_package(
            self.manager.clone(),
            self.platform.clone(),
            self.package(),
            storage_id,
            Box::new(vec![0; 64]),
            false,
        )
        .unwrap()
    }

    /// Installs the package, and goes on with the installation in the file if there is one.
    fn task_with_file(&self, storage_id: StorageId) -> PackageInstallTask {
        let files: Arc<dyn FileSystem> = Arc::new(self.sd_card.clone());
        if self.sd_card.read("/context").is_none() {
            FileInstallTaskData::create(&files, CONTEXT, 4).unwrap();
        }
        InstallTask::new(
            self.manager.clone(),
            self.platform.clone(),
            PackageSource::new(self.package(), Box::new(vec![0; 64])),
            Box::new(FileInstallTaskData::open(files, CONTEXT).unwrap()),
            InstallTaskOptions {
                storage_id,
                config: InstallConfig::empty(),
                firmware_variation_id: FirmwareVariationId(0),
            },
        )
        .unwrap()
    }

    fn update(&self, options: &SystemUpdateOptions) -> Result<PackageSystemUpdateTask> {
        PackageSystemUpdateTask::from_system_update(
            self.manager.clone(),
            self.platform.clone(),
            self.package(),
            Arc::new(self.sd_card.clone()),
            CONTEXT,
            Box::new(vec![0; 64]),
            options,
        )
    }

    fn storage(&self, id: StorageId) -> Arc<dyn ContentStorage> {
        self.manager.open_content_storage(id).unwrap()
    }

    fn database(&self, id: StorageId) -> Arc<dyn ContentMetaDatabase> {
        self.manager.open_content_meta_database(id).unwrap()
    }

    fn place_holders(&self, id: StorageId) -> usize {
        let mut ids = [ams_ncm_types::PlaceHolderId::INVALID; 16];
        self.storage(id).list_place_holder(&mut ids).unwrap()
    }
}

fn state<S: InstallSource>(task: &InstallTask<S>) -> InstallProgressState {
    task.progress().state
}

#[test]
fn a_package_gets_to_the_sd_card() {
    let console = Console::new();
    let [program, icon] = console.add_application();
    let task = console.task(StorageId::ANY);
    assert_eq!(state(&task), InstallProgressState::NOT_PREPARED);
    assert_eq!(task.commit(), Err(ncm::INVALID_INSTALL_TASK_STATE));
    // This is final, except for a new start.
    assert_eq!(state(&task), InstallProgressState::FATAL);
    let last_result = task.progress().last_result();
    assert_eq!(last_result, Err(ncm::INVALID_INSTALL_TASK_STATE));
    task.reset_last_result();
    task.prepare_again();

    task.prepare().unwrap();
    assert_eq!(state(&task), InstallProgressState::PREPARED);
    let meta_size = task.progress().total_size - 1010;
    assert!(meta_size > 0x20);
    assert_eq!(task.progress().installed_size, 0);
    // The content meta was in the contents of the system only for a moment.
    assert_eq!(console.place_holders(StorageId::BUILT_IN_SYSTEM), 0);
    assert_eq!(console.place_holders(StorageId::SD_CARD), 3);
    assert_eq!(task.calculate_required_size(), Ok(0));
    assert_eq!(task.find_max_required_system_version(), Ok(77));
    assert_eq!(task.find_max_required_application_version(), Ok(0));
    assert_eq!(task.includes_ex_fat_driver(), Ok(false));

    let id = StorageId::SD_CARD;
    let size = task.calculate_contents_size(APPLICATION, id);
    assert_eq!(size, Ok(meta_size + 1010));
    let mut sizes = [InstallTaskOccupiedSize::default(); 2];
    assert_eq!(task.list_occupied_size(&mut sizes, 0), Ok(1));
    assert_eq!((sizes[0].size, sizes[0].storage_id), (meta_size + 1010, id));
    let path = |content_type| {
        task.prepared_place_holder_path(APPLICATION.id, ContentMetaType::APPLICATION, content_type)
    };
    let program_path = text(&path(ContentType::PROGRAM).unwrap());
    assert!(program_path.starts_with("@SdCardContent://placehld/"));
    assert_eq!(path(ContentType::DATA), Err(ncm::PLACE_HOLDER_NOT_FOUND));

    // Both contents have the same ticket in this test.
    let mut rights_ids = [RightsId::default(); 1];
    let count = task.list_rights_ids(&mut rights_ids, APPLICATION, 0);
    assert_eq!(count, Ok(1));
    assert_eq!(rights_ids[0], rights_id_of(&program_path));
    assert_eq!(task.list_rights_ids(&mut rights_ids, APPLICATION, 1), Ok(0));
    let result = task.list_rights_ids(&mut [], APPLICATION, 0);
    assert_eq!(result, Err(ncm::BUFFER_INSUFFICIENT));
    let other = ContentMetaKey::application(ApplicationId(1), 1);
    let result = task.list_rights_ids(&mut rights_ids, other, 0);
    assert_eq!(result, Err(ncm::CONTENT_META_NOT_FOUND));

    task.execute().unwrap();
    assert_eq!(state(&task), InstallProgressState::DOWNLOADED);
    assert_eq!(task.progress().installed_size, meta_size + 1010);
    assert_eq!(task.throughput().installed, meta_size + 1010);
    let storage = console.storage(id);
    assert_eq!(storage.has(program.info.content_id), Ok(false));

    task.commit().unwrap();
    assert_eq!(state(&task), InstallProgressState::COMMITTED);
    assert_eq!(console.place_holders(id), 0);
    for (content, data) in [(program, &[1; 1000][..]), (icon, &[2; 10])] {
        let mut buffer = vec![0; data.len()];
        let content_id = content.info.content_id;
        storage
            .read_content_id_file(&mut buffer, content_id, 0)
            .unwrap();
        assert_eq!(buffer, data);
    }
    let database = console.database(id);
    let found = database.content_id_by_type(APPLICATION, ContentType::PROGRAM);
    assert_eq!(found, Ok(program.info.content_id));
    assert_eq!(database.required_system_version(APPLICATION), Ok(77));

    // The second time everything is there already.
    let task = console.task(StorageId::ANY);
    task.prepare_and_execute().unwrap();
    assert_eq!(task.progress().installed_size, 0);
    assert_eq!(console.place_holders(id), 0);
    task.commit().unwrap();
}

/// Puts files into a partition image.
fn partition(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let (mut entries, mut names, mut data) = (Vec::new(), Vec::new(), Vec::new());
    for (name, bytes) in files {
        entries.extend((data.len() as u64).to_le_bytes());
        entries.extend((bytes.len() as u64).to_le_bytes());
        entries.extend((names.len() as u64).to_le_bytes());
        names.extend(name.bytes().chain([0]));
        data.extend(bytes);
    }
    let mut image = b"PFS0".to_vec();
    image.extend((files.len() as u32).to_le_bytes());
    image.extend((names.len() as u64).to_le_bytes());
    [image, entries, names, data].concat()
}

#[test]
fn a_package_can_be_a_single_file() {
    let console = Console::new();
    let contents = console.add_application();
    let prefix = format!("{PACKAGE}/");
    let files: Vec<_> = console
        .sd_card
        .files()
        .iter()
        .filter_map(|path| {
            let name = path.strip_prefix(&prefix)?;
            Some((name.to_string(), console.sd_card.read(path)?))
        })
        .collect();
    assert_eq!(files.len(), 3);
    let image = partition(&files);

    let open = |image: &[u8]| {
        console.sd_card.write("/package.nsp", image);
        let path = ams_fs::Path::from_static("/package.nsp");
        let file = console.sd_card.open_file(path, ams_fs::OpenMode::READ)?;
        ContentRoot::from_submission_package(file)
    };
    let task = PackageInstallTask::from_package(
        console.manager.clone(),
        console.platform.clone(),
        open(&image).unwrap(),
        StorageId::SD_CARD,
        Box::new(vec![0; 64]),
        false,
    )
    .unwrap();
    task.prepare_and_execute().unwrap();
    task.commit().unwrap();
    let storage = console.storage(StorageId::SD_CARD);
    for content in contents {
        assert_eq!(storage.has(content.info.content_id), Ok(true));
    }
    let database = console.database(StorageId::SD_CARD);
    assert_eq!(database.has(APPLICATION), Ok(true));

    let error = open(b"PFS1 is not a package").unwrap_err();
    assert_eq!(error, fs::PARTITION_SIGNATURE_VERIFICATION_FAILED);
    assert_eq!(open(&image[..0x20]).unwrap_err(), fs::OUT_OF_RANGE);
}

#[test]
fn lists_have_an_offset_and_a_filter() {
    let console = Console::new();
    console.add_application();
    let add_on = ContentMetaKey::new(0x1_1001, 9, ContentMetaType::ADD_ON_CONTENT);
    let header = AddOnContentMetaExtendedHeader {
        application_id: ApplicationId(APPLICATION.id),
        required_application_version: 3,
        ..Zeroable::zeroed()
    };
    console.add_meta(&PackagedMeta::new(add_on, &header));
    let task = console.task(StorageId::SD_CARD);
    task.prepare_and_execute().unwrap();
    assert_eq!(task.find_max_required_application_version(), Ok(3));

    let mut keys = [StorageContentMetaKey::zeroed(); 4];
    let all = ListContentMetaKeyFilter::ALL;
    assert_eq!(task.list_content_meta_key(&mut keys, 0, all), Ok(2));
    let [first, second] = [keys[0], keys[1]];
    assert_eq!(task.list_content_meta_key(&mut keys[..1], 1, all), Ok(1));
    assert_eq!(keys[0], second);
    assert_eq!(task.list_content_meta_key(&mut keys, 2, all), Ok(0));

    let mut applications = [ApplicationContentMetaKey::zeroed(); 4];
    let count = task.list_application_content_meta_key(&mut applications, 0);
    assert_eq!(count, Ok(2));
    assert_eq!(applications[1].application_id.0, APPLICATION.id);

    // Each key can be committed once.
    let list = |filter| {
        let mut keys = [StorageContentMetaKey::zeroed(); 4];
        let count = task.list_content_meta_key(&mut keys, 0, filter).unwrap();
        keys[..count].to_vec()
    };
    task.commit_keys(&[first]).unwrap();
    assert_eq!(state(&task), InstallProgressState::DOWNLOADED);
    assert_eq!(list(ListContentMetaKeyFilter::COMMITTED), [first]);
    assert_eq!(list(ListContentMetaKeyFilter::NOT_COMMITTED), [second]);
    let error = Err(ncm::LIST_PARTIALLY_NOT_COMMITTED);
    assert_eq!(task.commit_keys(&[first, second]), error);
    assert_eq!(state(&task), InstallProgressState::FATAL);
}

#[test]
fn a_wrong_content_is_not_installed() {
    let console = Console::new();
    let [program, _] = console.add_application();
    let path = format!("{PACKAGE}/{}.nca", program.info.content_id);
    console.sd_card.write(&path, &[3; 1000]);
    let task = console.task(StorageId::SD_CARD);
    task.prepare().unwrap();
    assert_eq!(task.execute(), Err(ncm::INVALID_CONTENT_HASH));
    assert_eq!(
        task.progress().last_result(),
        Err(ncm::INVALID_CONTENT_HASH)
    );
    assert_eq!(state(&task), InstallProgressState::PREPARED);

    task.cleanup().unwrap();
    assert_eq!(console.place_holders(StorageId::SD_CARD), 0);
    assert_eq!(task.progress(), InstallProgress::default());
    assert_eq!(task.count(), 0);
}

#[test]
fn an_installation_goes_on_after_a_restart() {
    let id = StorageId::SD_CARD;
    let console = Console::new();
    console.add_application();
    let task = console.task_with_file(id);
    task.cancel();
    assert_eq!(task.can_continue(), Err(ncm::CREATE_PLACE_HOLDER_CANCELLED));
    task.reset_cancel();
    task.prepare().unwrap();
    let total_size = task.progress().total_size;

    // Some steps of the program work, but not all of them.
    let contents = console.contents(ContentStorageId::SD_CARD);
    let error = fs::NOT_ENOUGH_FREE_SPACE_SD_CARD;
    contents.fail_after(5, error);
    assert_eq!(task.execute(), Err(error));
    contents.stop_failures();
    let installed_size = task.progress().installed_size;
    assert!(0 < installed_size && installed_size < 1000);
    drop(task);

    let task = console.task_with_file(id);
    let progress = task.progress();
    assert_eq!(progress.state, InstallProgressState::PREPARED);
    assert_eq!(progress.last_result(), Err(error));
    assert_eq!(progress.installed_size, installed_size);
    assert_eq!(progress.total_size, total_size);
    // The hash of the first part is still there, or this would fail.
    task.execute().unwrap();
    assert_eq!(task.progress().installed_size, total_size);
    task.commit().unwrap();
    assert_eq!(console.database(id).has(APPLICATION), Ok(true));
}

#[test]
fn an_error_during_the_commit_is_final() {
    let id = StorageId::SD_CARD;
    let console = Console::new();
    console.add_application();
    let task = console.task_with_file(id);
    task.prepare_and_execute().unwrap();
    let contents = console.contents(ContentStorageId::SD_CARD);
    let error = fs::NOT_ENOUGH_FREE_SPACE_SD_CARD;
    contents.fail_after(1, error);
    assert_eq!(task.commit(), Err(error));
    assert_eq!(state(&task), InstallProgressState::FATAL);
    // Nothing is in the database without all of its contents.
    assert_eq!(console.database(id).has(APPLICATION), Ok(false));
    drop(task);
    let task = console.task_with_file(id);
    assert_eq!(state(&task), InstallProgressState::FATAL);
}

#[test]
fn others_can_cancel_an_installation() {
    let console = Console::new();
    console.add_application();
    let task = console.task(StorageId::SD_CARD);
    // Already the content meta needs a placeholder.
    task.cancel();
    assert_eq!(task.prepare(), Err(ncm::WRITE_PLACE_HOLDER_CANCELLED));
    task.reset_cancel();
    task.prepare().unwrap();
    task.cancel();
    assert_eq!(task.can_continue(), Err(ncm::WRITE_PLACE_HOLDER_CANCELLED));
    assert_eq!(task.execute(), Err(ncm::WRITE_PLACE_HOLDER_CANCELLED));
    task.reset_cancel();
    task.execute().unwrap();
}

#[test]
fn damaged_packages_leave_nothing_behind() {
    let console = Console::new();
    let mut meta = PackagedMeta::new(APPLICATION, &ApplicationMetaExtendedHeader::zeroed());
    meta.contents = vec![PackagedContentInfo::zeroed(); 3];
    let data = [META_MAGIC, &meta.build()[..0x60]].concat();
    let name = "00112233445566778899aabbccddeeff";
    let path = format!("{PACKAGE}/{name}.cnmt.nca");
    console.sd_card.write(&path, &data);
    let task = console.task(StorageId::SD_CARD);
    assert_eq!(task.prepare(), Err(fs::OUT_OF_RANGE));
    assert_eq!(console.place_holders(StorageId::BUILT_IN_SYSTEM), 0);

    console.sd_card.write(&path, b"no content");
    let task = console.task(StorageId::SD_CARD);
    assert_eq!(task.prepare(), Err(fs::TARGET_NOT_FOUND));
    assert_eq!(console.place_holders(StorageId::BUILT_IN_SYSTEM), 0);

    // This is the first file.
    let path = format!("{PACKAGE}/00.cnmt.nca");
    console.sd_card.write(&path, &data);
    let task = console.task(StorageId::SD_CARD);
    assert_eq!(task.prepare(), Err(ncm::INVALID_PACKAGE_FORMAT));
}

#[test]
fn patches_can_be_installed_as_a_difference() {
    let console = Console::new();
    let fragment = console.add_content(b"difference", ContentType::DELTA_FRAGMENT);
    let program = console.add_content(b"program", ContentType::PROGRAM);
    let id = PatchId(0x1_0800);
    let header = PatchMetaExtendedDataHeader {
        delta_count: 1,
        delta_content_total_count: 1,
        ..Zeroable::zeroed()
    };
    let mut delta = PatchDeltaHeader::zeroed();
    delta.delta.source_version = 2;
    delta.delta.destination_version = 3;
    delta.content_count = 1;
    let extended_data = [bytes_of(&header), bytes_of(&delta), bytes_of(&fragment)].concat();
    let extended_header = PatchMetaExtendedHeader {
        extended_data_size: extended_data.len() as u32,
        ..Zeroable::zeroed()
    };
    let mut meta = PackagedMeta::new(ContentMetaKey::patch(id, 3), &extended_header);
    meta.contents = vec![program, fragment];
    meta.extended_data = extended_data;
    let (content_id, size) = console.add_meta(&meta);

    let prepare = |source_version| {
        let task = console.task(StorageId::SD_CARD);
        let info = InstallContentMetaInfo::new(content_id, size, None);
        task.prepare_content_meta(&info, None, source_version)?;
        let data = task.content_meta(0)?;
        let reader = InstallContentMetaReader::new(&data)?;
        let types = reader.contents().map(|content| content.content_type());
        Ok::<_, Error>(types.collect::<Vec<_>>())
    };
    assert_eq!(
        prepare(Some(2)),
        Ok(vec![ContentType::META, ContentType::DELTA_FRAGMENT])
    );
    assert_eq!(
        prepare(None),
        Ok(vec![ContentType::META, ContentType::PROGRAM])
    );
    assert_eq!(prepare(Some(1)), Err(ncm::DELTA_NOT_FOUND));

    let task = console.task(StorageId::SD_CARD);
    let info = InstallContentMetaInfo::new(content_id, size, None);
    let result = task.prepare_content_meta(&info, Some(APPLICATION), None);
    assert_eq!(result, Err(ncm::UNEXPECTED_CONTENT_META_PREPARED));
}

const UPDATE: ContentMetaKey = ContentMetaKey::system_update(SystemUpdateId(0x816), 10);

fn system_program(id: u64, version: u32) -> ContentMetaKey {
    ContentMetaKey::new(id, version, ContentMetaType::SYSTEM_PROGRAM)
}

/// Adds a system update with a program, a program without restart, and one for exFAT.
fn add_system_update(console: &Console, version: u32) {
    let mut infos = Vec::new();
    for (id, attributes) in [
        (1, ContentMetaAttributes::empty()),
        (2, ContentMetaAttributes::REBOOTLESS),
        (3, ContentMetaAttributes::INCLUDES_EX_FAT_DRIVER),
    ] {
        let key = system_program(id, version);
        let mut meta = PackagedMeta::new(key, &[0u8; 0]);
        meta.header.attributes = attributes;
        let data = [id as u8, version as u8];
        meta.contents = vec![console.add_content(&data, ContentType::PROGRAM)];
        console.add_meta(&meta);
        let content_type = ContentMetaType::SYSTEM_PROGRAM;
        infos.push(ContentMetaInfo::new(id, version, content_type, attributes));
    }
    let header = SystemUpdateMetaExtendedHeader {
        extended_data_size: 0,
    };
    let key = ContentMetaKey::system_update(SystemUpdateId(UPDATE.id), version);
    let mut meta = PackagedMeta::new(key, &header);
    meta.content_metas = infos;
    console.add_meta(&meta);
}

fn system_keys(console: &Console) -> Vec<(u64, u32)> {
    let mut keys = [ContentMetaKey::default(); 16];
    let database = console.database(StorageId::BUILT_IN_SYSTEM);
    let count = database.list_all(&mut keys).unwrap();
    keys[..count.written]
        .iter()
        .map(|key| (key.id, key.version))
        .collect()
}

fn install_update(console: &Console, options: &SystemUpdateOptions) -> SystemUpdateTaskApplyInfo {
    let task = console.update(options).unwrap();
    task.prepare().unwrap();
    let apply_info = task.system_update_task_apply_info().unwrap();
    task.execute().unwrap();
    task.commit().unwrap();
    apply_info
}

#[test]
fn a_system_update_brings_everything_it_lists() {
    let console = Console::new();
    let missing = console.update(&SystemUpdateOptions::default());
    let result = missing.unwrap().prepare();
    assert_eq!(result, Err(ncm::SYSTEM_UPDATE_NOT_FOUND_IN_PACKAGE));

    add_system_update(&console, 10);
    let task = console.update(&SystemUpdateOptions::default()).unwrap();
    assert!(console.sd_card.read("/context").is_some());
    assert_eq!(task.system_update_meta_key(), None);
    task.prepare().unwrap();
    assert_eq!(task.system_update_meta_key(), Some(UPDATE));
    assert_eq!(
        task.system_update_task_apply_info(),
        Ok(SystemUpdateTaskApplyInfo::REQUIRE_REBOOT)
    );
    // The update and two programs, each with its content meta. exFAT is not wanted.
    assert_eq!(task.count(), 3);
    assert_eq!(console.place_holders(StorageId::BUILT_IN_SYSTEM), 5);
    assert_eq!(task.includes_ex_fat_driver(), Ok(false));
    task.execute().unwrap();
    assert_eq!(system_keys(&console), []);
    task.commit().unwrap();
    assert_eq!(system_keys(&console), [(1, 10), (2, 10), (UPDATE.id, 10)]);

    // Nothing stays of the task itself.
    drop(task);
    assert_eq!(console.sd_card.read("/context"), None);
    let database = console
        .manager
        .open_content_meta_database(StorageId::GAME_CARD);
    assert_eq!(
        database.err(),
        Some(ncm::GAME_CARD_CONTENT_META_DATABASE_NOT_ACTIVE)
    );
    let storage = console.storage(StorageId::BUILT_IN_SYSTEM);
    assert_eq!(storage.content_count(), Ok(5));

    // Only the part for exFAT is missing.
    let options = SystemUpdateOptions {
        requires_ex_fat_driver: true,
        ..Default::default()
    };
    install_update(&console, &options);
    let keys = [(1, 10), (2, 10), (3, 10), (UPDATE.id, 10)];
    assert_eq!(system_keys(&console), keys);
}

#[test]
fn an_older_system_update_needs_permission() {
    let console = Console::new();
    add_system_update(&console, 10);
    let mut options = SystemUpdateOptions {
        requires_ex_fat_driver: true,
        ..Default::default()
    };
    install_update(&console, &options);

    for path in console.sd_card.files() {
        console
            .sd_card
            .delete_file(ams_fs::Path::fixed(path.as_bytes()).unwrap())
            .unwrap();
    }
    add_system_update(&console, 5);
    options.requires_ex_fat_driver = false;
    let task = console.update(&options).unwrap();
    task.prepare().unwrap();
    assert_eq!(task.count(), 1);
    assert_eq!(
        task.system_update_task_apply_info(),
        Ok(SystemUpdateTaskApplyInfo::REQUIRE_NO_REBOOT)
    );
    drop(task);

    options.allows_downgrade = true;
    install_update(&console, &options);
    assert_eq!(system_keys(&console), [(1, 5), (2, 5), (UPDATE.id, 5)]);
}

#[test]
fn the_file_of_an_installation_keeps_its_content_metas() {
    let files: Arc<dyn FileSystem> = Arc::new(MemoryFileSystem::new());
    FileInstallTaskData::create(&files, CONTEXT, 3).unwrap();
    let open = || FileInstallTaskData::open(files.clone(), CONTEXT).unwrap();
    let meta = |id| {
        let key = ContentMetaKey::application(ApplicationId(id), 1);
        let meta = PackagedMeta::new(key, &ApplicationMetaExtendedHeader::zeroed()).build();
        let content = InstallContentInfo::zeroed();
        PackagedContentMetaReader::new(&meta)
            .unwrap()
            .to_install_content_meta(&content)
            .unwrap()
    };

    let mut data = open();
    for id in 1..=3 {
        data.push(&meta(id)).unwrap();
    }
    assert_eq!(data.push(&meta(4)), Err(ncm::BUFFER_INSUFFICIENT));
    let error = Err(ncm::INVALID_CONTENT_HASH);
    data.set_last_result(error).unwrap();
    data.set_state(InstallProgressState::PREPARED).unwrap();
    let info = SystemUpdateTaskApplyInfo::REQUIRE_REBOOT;
    data.set_system_update_task_apply_info(info).unwrap();

    let mut data = open();
    assert_eq!(data.state(), (InstallProgressState::PREPARED, error));
    assert_eq!(data.system_update_task_apply_info(), info);
    assert_eq!(data.get(1), Ok(meta(2)));
    assert_eq!((data.has(3), data.has(4)), (Ok(true), Ok(false)));
    data.update(1, &meta(5)).unwrap();
    assert_eq!(data.update(1, &[0; 3]), Err(ncm::BUFFER_INSUFFICIENT));

    let key = |id| ContentMetaKey::application(ApplicationId(id), 1);
    data.delete(&[key(1), key(9)]).unwrap();
    for data in [data, open()] {
        assert_eq!(data.count(), 2);
        assert_eq!(data.get(0), Ok(meta(5)));
        assert_eq!(data.get(1), Ok(meta(3)));
    }

    open().cleanup().unwrap();
    assert_eq!(open().count(), 0);
}

#[test]
fn a_damaged_file_of_an_installation_is_an_error() {
    let console = Console::new();
    console.add_application();
    let task = console.task_with_file(StorageId::SD_CARD);
    task.prepare().unwrap();
    drop(task);
    let context = console.sd_card.read("/context").unwrap();
    let open = |context: &[u8]| {
        console.sd_card.write("/context", context);
        let data = FileInstallTaskData::open(Arc::new(console.sd_card.clone()), CONTEXT)?;
        data.progress()
    };
    open(&context).unwrap();
    assert_eq!(open(&context[..0x10]), Err(fs::OUT_OF_RANGE));
    assert_eq!(open(&context[..0x100]), Err(fs::OUT_OF_RANGE));
    // The size of the first content meta.
    let mut damaged = context.clone();
    damaged[0x20..0x28].fill(0xFF);
    assert_eq!(open(&damaged), Err(ncm::ALLOCATION_FAILED));
    damaged[0x20..0x28].copy_from_slice(&0x20u64.to_le_bytes());
    assert_eq!(open(&damaged), Err(ncm::INVALID_CONTENT_META_FILE_SIZE));
}
