// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ams_fs::{BisPartitionId, ContentAttributes, ContentStorageId, SaveDataFlags};
use ams_ncm::meta::ApplicationMetaExtendedHeader;
use ams_ncm::*;
use ams_ncm_mock::files::MemoryFileSystem;
use ams_ncm_mock::platform::{Console, TestPlatform, heap_state, text};
use ams_ncm_mock::{PackagedMeta, content_id, meta_heap, packaged_content, place_holder_id};
use ams_ncm_types::{ApplicationId, ContentMetaKey, ContentType, StorageId};
use ams_os::set_target_firmware;
use ams_results::{Error, Result, fs, ncm};
use ams_sf::TargetFirmware;
use bytemuck::Zeroable;

const SYSTEM_SAVE_DATA: u64 = 0x8000_0000_0000_0120;
const SD_CARD_SAVE_DATA: u64 = 0x8000_0000_0000_0124;

fn key(id: u64) -> ContentMetaKey {
    ContentMetaKey::application(ApplicationId(id), 1)
}

/// Adds the content meta of a program whose content has the same number.
fn add_meta(platform: &TestPlatform, path: &str, id: u64) {
    let header = ApplicationMetaExtendedHeader::zeroed();
    let mut meta = PackagedMeta::new(key(id), &header);
    meta.contents = vec![packaged_content(id as u8, 0x40, ContentType::PROGRAM)];
    let files = MemoryFileSystem::new();
    files.write("/Application.cnmt", &meta.build());
    let mut metas = platform.metas.lock().unwrap();
    metas.insert(path.to_string(), Arc::new(files));
}

/// The firmware is the same for all threads, so that only one test can run at a time.
static FIRMWARE: Mutex<()> = Mutex::new(());

fn lock_firmware(firmware: TargetFirmware) -> MutexGuard<'static, ()> {
    let guard = FIRMWARE.lock().unwrap_or_else(PoisonError::into_inner);
    set_target_firmware(firmware);
    guard
}

/// Makes a console with one program in the contents of the system.
fn console() -> Arc<TestPlatform> {
    let platform = Arc::new(TestPlatform::default());
    let files = edit(&platform, |console| {
        console.contents(ContentStorageId::SYSTEM)
    });
    let path = format!("registered/{}.nca", content_id(1));
    files.write(&format!("/{path}"), &[0; 0x20]);
    files.create_directories("/placehld");
    add_meta(&platform, &format!("@SystemContent://{path}"), 7);
    platform
}

fn edit<R>(platform: &TestPlatform, f: impl FnOnce(&mut Console) -> R) -> R {
    f(&mut platform.console.lock().unwrap())
}

fn start_with(
    platform: &Arc<TestPlatform>,
    config: &ContentManagerConfig,
) -> Result<LocalContentManager> {
    let heaps = ContentMetaHeaps {
        system: meta_heap(0x8_0000),
        game_card: meta_heap(0x8_0000),
        sd_and_user: meta_heap(0x28_0000),
        heap_state,
    };
    LocalContentManager::new(platform.clone(), heaps, config)
}

fn start(platform: &Arc<TestPlatform>) -> LocalContentManager {
    start_with(platform, &ContentManagerConfig::default()).unwrap()
}

fn count(manager: &LocalContentManager, storage_id: StorageId) -> Result<u32> {
    manager.open_content_meta_database(storage_id)?.count()
}

fn storage_error(manager: &LocalContentManager, storage_id: StorageId) -> Option<Error> {
    manager.open_content_storage(storage_id).err()
}

#[test]
fn a_console_without_database_gets_one() {
    let _guard = lock_firmware(TargetFirmware::V9_0_0);
    let platform = console();
    let manager = start(&platform);
    assert_eq!(count(&manager, StorageId::BUILT_IN_SYSTEM), Ok(1));
    let storage = manager.open_content_storage(StorageId::BUILT_IN_SYSTEM);
    assert_eq!(storage.unwrap().content_count(), Ok(1));
    drop(manager);

    // The next start uses the saved one, and an update of the flags.
    edit(&platform, |console| {
        let save_data = console.save_data.get_mut(&SYSTEM_SAVE_DATA).unwrap();
        assert!(save_data.files.read("/meta/imkvdb.arc").is_some());
        save_data.flags = SaveDataFlags::empty();
    });
    platform.metas.lock().unwrap().clear();
    let manager = start(&platform);
    assert_eq!(count(&manager, StorageId::BUILT_IN_SYSTEM), Ok(1));
    let flags = edit(&platform, |console| {
        console.save_data[&SYSTEM_SAVE_DATA].flags
    });
    assert_eq!(
        flags,
        SaveDataFlags::KEEP_AFTER_RESETTING_SYSTEM_SAVE_DATA
            | SaveDataFlags::KEEP_AFTER_REFURBISHMENT
    );
}

#[test]
fn a_damaged_database_is_built_again() {
    let _guard = lock_firmware(TargetFirmware::V9_0_0);
    let platform = console();
    drop(start(&platform));
    let files = edit(&platform, |console| {
        console.save_data[&SYSTEM_SAVE_DATA].files.clone()
    });
    files.write("/meta/imkvdb.arc", b"IMKV\0\0\0\0\xff\0\0\0");
    ams_fs::FileSystem::commit(&files).unwrap();
    let manager = start(&platform);
    assert_eq!(count(&manager, StorageId::BUILT_IN_SYSTEM), Ok(1));
}

#[test]
fn a_new_console_gets_the_directories() {
    let _guard = lock_firmware(TargetFirmware::V1_0_0);
    let platform = Arc::new(TestPlatform::default());
    let manager = start(&platform);
    assert_eq!(count(&manager, StorageId::BUILT_IN_SYSTEM), Ok(0));
    edit(&platform, |console| {
        // 1.0.0 only has this flag.
        assert_eq!(
            console.save_data[&SYSTEM_SAVE_DATA].flags,
            SaveDataFlags::KEEP_AFTER_RESETTING_SYSTEM_SAVE_DATA
        );
    });

    // Programs do not have to activate what they open there.
    manager.create_content_storage(StorageId::SD_CARD).unwrap();
    assert_eq!(storage_error(&manager, StorageId::SD_CARD), None);
    let missing = Err(fs::TARGET_NOT_FOUND);
    assert_eq!(count(&manager, StorageId::SD_CARD), missing);
    manager
        .create_content_meta_database(StorageId::SD_CARD)
        .unwrap();
    assert_eq!(count(&manager, StorageId::SD_CARD), Ok(0));
}

/// Makes a console whose save data is gone after the database was built.
fn console_that_loses_save_data() -> Arc<TestPlatform> {
    let platform = console();
    let archive = {
        let manager = start(&platform);
        let database = manager.open_content_meta_database(StorageId::BUILT_IN_SYSTEM);
        let database = database.unwrap();
        database.set(key(0x99), &[0; 0x20]).unwrap();
        database.commit().unwrap();
        edit(&platform, |console| {
            let save_data = &console.save_data[&SYSTEM_SAVE_DATA];
            save_data.files.read("/meta/imkvdb.arc").unwrap()
        })
    };
    edit(&platform, |console| {
        let partition = console.partition(BisPartitionId::SYSTEM);
        partition.write("/cnmtdb.arc", &archive);
        console.save_data.clear();
        console.save_data_openings = (0, 5);
    });
    platform
}

#[test]
fn a_lost_database_is_imported_or_built() {
    let build = ContentManagerConfig {
        build_system_database: true,
        ..Default::default()
    };
    let import = ContentManagerConfig {
        import_database_from_sd_card: true,
        ..Default::default()
    };
    let start = |firmware, config, is_signed| {
        let _guard = lock_firmware(firmware);
        let platform = console_that_loses_save_data();
        edit(&platform, |console| console.is_signed = is_signed);
        let manager = start_with(&platform, &config).unwrap();
        count(&manager, StorageId::BUILT_IN_SYSTEM).unwrap()
    };
    // The partition has two entries, and the contents only one.
    assert_eq!(start(TargetFirmware::V9_0_0, build, false), 2);
    assert_eq!(start(TargetFirmware::V4_0_0, build, false), 1);
    assert_eq!(start(TargetFirmware::V9_0_0, import, true), 2);
    assert_eq!(start(TargetFirmware::V9_0_0, import, false), 0);
    let none = ContentManagerConfig::default();
    assert_eq!(start(TargetFirmware::V9_0_0, none, false), 0);
    assert_eq!(start(TargetFirmware::V3_0_0, none, false), 1);
}

#[test]
fn storages_have_to_be_active() {
    let _guard = lock_firmware(TargetFirmware::V9_0_0);
    let platform = console();
    let manager = start(&platform);
    let database_error = |id| manager.open_content_meta_database(id).err();
    for (id, storage, database) in [
        (
            StorageId::BUILT_IN_USER,
            ncm::BUILT_IN_USER_CONTENT_STORAGE_NOT_ACTIVE,
            ncm::BUILT_IN_USER_CONTENT_META_DATABASE_NOT_ACTIVE,
        ),
        (
            StorageId::SD_CARD,
            ncm::SD_CARD_CONTENT_STORAGE_NOT_ACTIVE,
            ncm::SD_CARD_CONTENT_META_DATABASE_NOT_ACTIVE,
        ),
        (
            StorageId::GAME_CARD,
            ncm::GAME_CARD_CONTENT_STORAGE_NOT_ACTIVE,
            ncm::GAME_CARD_CONTENT_META_DATABASE_NOT_ACTIVE,
        ),
        (
            StorageId::HOST,
            ncm::UNKNOWN_CONTENT_STORAGE_NOT_ACTIVE,
            ncm::UNKNOWN_CONTENT_META_DATABASE_NOT_ACTIVE,
        ),
        (StorageId::NONE, ncm::UNKNOWN_STORAGE, ncm::UNKNOWN_STORAGE),
        (StorageId::ANY, ncm::UNKNOWN_STORAGE, ncm::UNKNOWN_STORAGE),
    ] {
        assert_eq!(storage_error(&manager, id), Some(storage));
        assert_eq!(database_error(id), Some(database));
    }
}

#[test]
fn the_sd_card_can_come_and_go() {
    let id = StorageId::SD_CARD;
    let _guard = lock_firmware(TargetFirmware::V9_0_0);
    let platform = console();
    let manager = start(&platform);
    assert_eq!(
        manager.verify_content_storage(id),
        Err(ncm::CONTENT_STORAGE_BASE_NOT_FOUND)
    );
    let missing = Err(fs::TARGET_NOT_FOUND);
    assert_eq!(manager.verify_content_meta_database(id), missing);

    manager.create_content_storage(id).unwrap();
    manager.create_content_meta_database(id).unwrap();
    for _ in 0..2 {
        manager.verify_content_storage(id).unwrap();
        manager.verify_content_meta_database(id).unwrap();
        manager.activate_content_storage(id).unwrap();
        manager.activate_content_meta_database(id).unwrap();
        assert_eq!(
            manager.create_content_storage(id),
            Err(fs::MOUNT_NAME_ALREADY_EXISTS)
        );
        // Both work while the storage is active, too.
        manager.verify_content_meta_database(id).unwrap();
        manager.activate_content_meta_database(id).unwrap();

        let storage = manager.open_content_storage(id).unwrap();
        let database = manager.open_content_meta_database(id).unwrap();
        let (place_holder, content) = (place_holder_id(1), content_id(1));
        if !storage.has(content).unwrap() {
            assert_eq!(database.count(), Ok(0));
            storage
                .create_place_holder(place_holder, content, 4)
                .unwrap();
            storage
                .write_place_holder(place_holder, 0, b"data")
                .unwrap();
            storage.register(place_holder, content).unwrap();
            database.set(key(1), &[0; 0x20]).unwrap();
            database.commit().unwrap();
        }
        assert_eq!(database.count(), Ok(1));
        let path = text(&storage.path(content).unwrap());
        assert!(path.starts_with("@SdCardContent://registered/000000"));

        manager.inactivate_content_storage(id).unwrap();
        manager.inactivate_content_meta_database(id).unwrap();
        // The program still has both, but they do not keep the SD card busy.
        assert_eq!(storage.has(content), Err(ncm::INVALID_CONTENT_STORAGE));
        assert_eq!(storage.free_space_size(), Err(fs::NOT_MOUNTED));
        assert_eq!(database.count(), Err(ncm::INVALID_CONTENT_META_DATABASE));
    }

    manager.cleanup_content_meta_database(id).unwrap();
    let is_there = |console: &mut Console| console.save_data.contains_key(&SD_CARD_SAVE_DATA);
    assert!(!edit(&platform, is_there));
}

#[test]
fn game_cards_have_a_database_in_memory() {
    let id = StorageId::GAME_CARD;
    let _guard = lock_firmware(TargetFirmware::V9_0_0);
    let platform = console();
    let manager = start(&platform);
    assert_eq!(
        manager.activate_content_storage(id),
        Err(fs::GAME_CARD_PRECONDITION_VIOLATION)
    );

    let card = MemoryFileSystem::new();
    card.write(&format!("/{}.nca", content_id(5)), b"content");
    edit(&platform, |console| console.game_card = Some(card));
    manager.activate_content_storage(id).unwrap();
    manager.activate_content_meta_database(id).unwrap();
    let storage = manager.open_content_storage(id).unwrap();
    let path = storage.path(content_id(5)).unwrap();
    let expected = format!("@GcS00000001://{}.nca", content_id(5));
    assert_eq!(text(&path), expected);

    let database = manager.open_content_meta_database(id).unwrap();
    database.set(key(1), &[0; 0x20]).unwrap();
    manager.inactivate_content_meta_database(id).unwrap();
    manager.activate_content_meta_database(id).unwrap();
    assert_eq!(count(&manager, id), Ok(0));
}

#[test]
fn contents_on_a_computer_are_forgotten_with_the_storage() {
    let id = StorageId::HOST;
    let _guard = lock_firmware(TargetFirmware::V9_0_0);
    let platform = console();
    let manager = start(&platform);
    manager.activate_content_storage(id).unwrap();
    let storage = manager.open_content_storage(id).unwrap();
    let path = Path::from_static("@Host:/C:/program.nca");
    storage.register_path(content_id(1), &path).unwrap();
    assert_eq!(storage.path(content_id(1)), Ok(path));

    manager.inactivate_content_storage(id).unwrap();
    manager.activate_content_storage(id).unwrap();
    let storage = manager.open_content_storage(id).unwrap();
    assert_eq!(storage.path(content_id(1)), Err(ncm::CONTENT_NOT_FOUND));
}

#[test]
fn system_contents_can_be_on_two_partitions() {
    let _guard = lock_firmware(TargetFirmware::V9_0_0);
    let platform = console_that_loses_save_data();
    edit(&platform, |console| {
        let system = console.partition(BisPartitionId::SYSTEM);
        let archive = system.read("/cnmtdb.arc").unwrap();
        let system = console.partition(BisPartitionId::SYSTEM_0);
        system.write("/cnmtdb.arc", &archive);
        let contents = console.contents(ContentStorageId::SYSTEM_0);
        contents.write(&format!("/registered/{}.nca", content_id(2)), &[0; 8]);
        contents.create_directories("/placehld");
    });
    let config = ContentManagerConfig {
        enable_integrated_system_content: true,
        ..Default::default()
    };
    let manager = start_with(&platform, &config).unwrap();
    let id = StorageId::BUILT_IN_SYSTEM;
    let storage = manager.open_content_storage(id).unwrap();
    let database = manager.open_content_meta_database(id).unwrap();
    assert_eq!(storage.size_from_content_id(content_id(2)), Ok(8));
    let other = storage.size_from_content_id(content_id(1));
    assert_eq!(other, Err(ncm::CONTENT_NOT_FOUND));
    assert_eq!(database.has(key(7)), Ok(true));
    // Nothing of this needs save data.
    assert!(edit(&platform, |console| console.save_data.is_empty()));

    let activate = |id| manager.activate_fs_content_storage(id);
    activate(ContentStorageId::SYSTEM).unwrap();
    assert_eq!(storage.size_from_content_id(content_id(1)), Ok(0x20));
    assert_eq!(activate(ContentStorageId(9)), Err(ncm::UNKNOWN_STORAGE));

    manager.inactivate_content_storage(id).unwrap();
    let result = storage.rights_id_from_content_id(content_id(1), ContentAttributes::empty());
    assert_eq!(result, Err(ncm::INVALID_CONTENT_STORAGE));
}

#[test]
fn the_memory_report_has_all_heaps() {
    let _guard = lock_firmware(TargetFirmware::V9_0_0);
    let platform = console();
    let manager = start(&platform);
    let report = manager.memory_report().unwrap();
    assert_eq!(report.heap.total_free_size, 0x1234);
    assert!(report.system_content_meta.peak_total_allocated_size > 0);
    assert_eq!(report.game_card_content_meta.peak_allocated_size, 0);
    let free = report.sd_and_user_content_meta.total_free_size;
    assert!(free > report.game_card_content_meta.total_free_size);
}

#[test]
fn installations_go_where_there_is_room() {
    let _guard = lock_firmware(TargetFirmware::V9_0_0);
    let platform = console();
    let manager = start(&platform);
    let select = |id, size| select_downloadable_storage(&manager, id, size);
    let full = Err(ncm::NOT_ENOUGH_INSTALL_SPACE);
    assert_eq!(select(StorageId::ANY, 1), full);
    for id in [StorageId::BUILT_IN_USER, StorageId::SD_CARD] {
        manager.create_content_storage(id).unwrap();
        manager.create_content_meta_database(id).unwrap();
        manager.activate_content_storage(id).unwrap();
        manager.activate_content_meta_database(id).unwrap();
        assert_eq!(select(StorageId::ANY, 1), Ok(id));
    }
    // The storages of the test have this much space.
    assert_eq!(
        select(StorageId::SD_CARD, (1 << 30) - 1),
        Ok(StorageId::SD_CARD)
    );
    assert_eq!(select(StorageId::ANY, 1 << 30), full);

    let patch = ams_ncm_types::PatchId(0x1800);
    let patch_storage = || select_patch_storage(&manager, StorageId::ANY, patch);
    assert_eq!(patch_storage(), Ok(StorageId::ANY));
    let install = |id, version| {
        let database = manager.open_content_meta_database(id).unwrap();
        let key = ContentMetaKey::patch(patch, version);
        database.set(key, &[0; 0x20]).unwrap();
    };
    install(StorageId::BUILT_IN_USER, 2);
    assert_eq!(patch_storage(), Ok(StorageId::BUILT_IN_USER));
    install(StorageId::SD_CARD, 1);
    assert_eq!(patch_storage(), Ok(StorageId::BUILT_IN_USER));
    install(StorageId::SD_CARD, 3);
    assert_eq!(patch_storage(), Ok(StorageId::SD_CARD));
}
