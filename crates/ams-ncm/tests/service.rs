// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

mod common;

use std::sync::Arc;

use ams_fs::{ContentAttributes, ContentStorageId};
use ams_ncm::interface::{
    ContentManagerClient, ContentMetaDatabaseClient, ContentStorageClient, IContentManager,
};
use ams_ncm::meta::*;
use ams_ncm::*;
use ams_ncm_types::{
    ApplicationContentMetaKey, ApplicationId, ContentId, ContentInstallType, ContentMetaKey,
    ContentMetaType, ContentType, DataId, PatchId, PlaceHolderId, ProgramId, StorageId,
};
use ams_os::set_target_firmware;
use ams_os::thread::{ThreadOptions, ThreadStorage};
use ams_results::{fs, ncm, svc};
use ams_sf::{Object, ServerManager, Session, TargetFirmware};
use ams_svc_user::simulation;
use bytemuck::Zeroable;
use common::platform::{TestPlatform, rights_id_of, text};
use common::{
    PackagedMeta, content_id, content_info, meta_heap, packaged_content, place_holder_id,
};

const SD_CARD: StorageId = StorageId::SD_CARD;

/// The service, and the same content manager without a session.
struct Services {
    server: &'static ServerManager<1, 32, 0x400>,
    service: Object<dyn IContentManager>,
    local: Arc<dyn ContentManager>,
}

impl Services {
    fn connect<T: From<Session>>(&self) -> T {
        let session = self.server.connect(self.service.clone()).unwrap();
        Session::new(session).unwrap().into()
    }
}

fn with_services(firmware: TargetFirmware, test: fn(&Services)) {
    simulation::run(move || {
        set_target_firmware(firmware);
        let heaps = ContentMetaHeaps {
            system: meta_heap(0x8_0000),
            game_card: meta_heap(0x8_0000),
            sd_and_user: meta_heap(0x28_0000),
            heap_state: common::platform::heap_state,
        };
        let platform = Arc::new(TestPlatform::default());
        let config = ContentManagerConfig::default();
        let local = Arc::new(LocalContentManager::new(platform, heaps, &config).unwrap());
        let pools = Box::leak(Box::new(ServicePools::<4>::new()));
        let service = ContentManagerService::new(local.clone(), pools);

        let server = Box::leak(Box::new(ServerManager::new()));
        let server: &'static ServerManager<1, 32, 0x400> = server;
        let storage = Box::leak(Box::new(ThreadStorage::<0x10000>::new()));
        let thread = storage.spawn(&ThreadOptions::new("server", 16), || server.run());
        test(&Services {
            server,
            service: Object::from_static(Box::leak(Box::new(service))),
            local,
        });
        server.request_stop();
        thread.unwrap().join();
    });
}

fn open_storage(services: &Services) -> (Arc<dyn ContentStorage>, Arc<dyn ContentStorage>) {
    let manager: RemoteContentManager = services.connect();
    manager.create_content_storage(SD_CARD).unwrap();
    manager.verify_content_storage(SD_CARD).unwrap();
    services.local.activate_content_storage(SD_CARD).unwrap();
    let remote = manager.open_content_storage(SD_CARD).unwrap();
    (
        remote,
        services.local.open_content_storage(SD_CARD).unwrap(),
    )
}

fn open_database(
    services: &Services,
) -> (Arc<dyn ContentMetaDatabase>, Arc<dyn ContentMetaDatabase>) {
    let manager: RemoteContentManager = services.connect();
    let local = &services.local;
    manager.create_content_meta_database(SD_CARD).unwrap();
    manager.verify_content_meta_database(SD_CARD).unwrap();
    local.activate_content_meta_database(SD_CARD).unwrap();
    let remote = manager.open_content_meta_database(SD_CARD).unwrap();
    (remote, local.open_content_meta_database(SD_CARD).unwrap())
}

/// Compares the results through the service with those without it.
macro_rules! assert_same {
    ($remote:ident, $local:ident: $($function:ident($($argument:expr),*);)+) => {$(
        let expected = $local.$function($($argument),*);
        assert_eq!($remote.$function($($argument),*), expected, stringify!($function));
    )+};
}

/// The offset is in the first piece of a transfer, and the end in the second one.
const LARGE: usize = 0x5_4321;

fn test_storage(services: &Services) {
    let firmware = ams_os::target_firmware();
    let (storage, local) = open_storage(services);
    let data: Vec<u8> = (0..LARGE).map(|index| (index % 251) as u8).collect();

    let id = storage.generate_place_holder_id().unwrap();
    assert_ne!(id, storage.generate_place_holder_id().unwrap());
    let size = LARGE as i64;
    storage
        .create_place_holder(id, content_id(1), size)
        .unwrap();
    assert_eq!(storage.has_place_holder(id), Ok(true));
    assert_eq!(storage.has_place_holder(place_holder_id(1)), Ok(false));
    storage.write_place_holder(id, 0, &[]).unwrap();
    storage.write_place_holder(id, 0x10, &data[0x10..]).unwrap();
    storage.write_place_holder(id, 0, &data[..0x10]).unwrap();
    for (offset, error) in [(-1, ncm::INVALID_OFFSET), (i64::MAX, fs::OUT_OF_RANGE)] {
        let result = storage.write_place_holder(id, offset, &data[..0x10]);
        assert_eq!(result, Err(error));
    }
    let path = storage.place_holder_path(id).unwrap();
    assert_eq!(Ok(path), local.place_holder_path(id));
    let mut ids = [PlaceHolderId::INVALID; 3];
    assert_eq!(storage.list_place_holder(&mut ids), Ok(1));
    assert_eq!(ids[0], id);

    storage.register(id, content_id(1)).unwrap();
    assert_eq!(storage.has(content_id(1)), Ok(true));
    assert_eq!(storage.has(content_id(2)), Ok(false));
    assert_eq!(storage.has_place_holder(id), Ok(false));
    assert_same!(storage, local:
        path(content_id(1));
        content_count();
        size_from_content_id(content_id(1));
        size_from_content_id(content_id(2));
    );
    let mut ids = [ContentId::INVALID; 3];
    assert_eq!(storage.list_content_id(&mut ids, 0), Ok(1));
    assert_eq!(ids[0], content_id(1));

    if firmware >= TargetFirmware::V2_0_0 {
        let mut buffer = vec![0; LARGE - 5];
        storage
            .read_content_id_file(&mut buffer, content_id(1), 5)
            .unwrap();
        assert_eq!(buffer, data[5..]);
        let result = storage.read_content_id_file(&mut buffer, content_id(1), 6);
        assert_eq!(result, Err(fs::OUT_OF_RANGE));
        let offset = LARGE as i64 - 3;
        storage
            .write_content_for_debug(content_id(1), offset, b"end")
            .unwrap();
        storage
            .read_content_id_file(&mut buffer[..3], content_id(1), offset)
            .unwrap();
        assert_eq!(&buffer[..3], b"end");

        let rights_id = rights_id_of(&text(&storage.path(content_id(1)).unwrap()));
        let has_key_generation = firmware >= TargetFirmware::V3_0_0;
        let key_generation = if has_key_generation { 7 } else { 0 };
        let expected = RightsId::new(rights_id.id, key_generation);
        let attributes = ContentAttributes::empty();
        let found = storage.rights_id_from_content_id(content_id(1), attributes);
        assert_eq!(found, Ok(expected));
        assert_same!(storage, local: free_space_size(); total_space_size(););

        storage
            .revert_to_place_holder(id, content_id(1), content_id(2))
            .unwrap();
        assert_eq!(storage.has(content_id(1)), Ok(false));
        assert_eq!(storage.has_place_holder(id), Ok(true));
        let path = storage.place_holder_path(id).unwrap();
        let expected = RightsId::new(rights_id_of(&text(&path)).id, key_generation);
        let found = storage.rights_id_from_place_holder_id(id, attributes);
        assert_eq!(found, Ok(expected));
        storage.set_place_holder_size(id, 0x123).unwrap();
        if firmware >= TargetFirmware::V4_0_0 {
            assert_eq!(storage.size_from_place_holder_id(id), Ok(0x123));
            storage.repair_invalid_file_attribute().unwrap();
        }
        if firmware >= TargetFirmware::V8_0_0 {
            let cache_id = content_id(9);
            let found = storage.rights_id_from_place_holder_id_with_cache(id, cache_id, attributes);
            assert_eq!(found, Ok(expected));
            // Nothing asks for the path of the content, which does not exist.
            assert_eq!(
                local.rights_id_from_content_id(cache_id, attributes),
                Ok(expected)
            );
        }
        storage.register(id, content_id(1)).unwrap();
    }
    if firmware >= TargetFirmware::V3_0_0 {
        storage.flush_place_holder().unwrap();
    }
    if firmware >= TargetFirmware::V13_0_0 {
        assert_same!(storage, local:
            register_path(content_id(1), &Path::EMPTY);
            clear_registered_path();
        );
    }
    if firmware >= TargetFirmware::V17_0_0 {
        assert_same!(storage, local: program_id(content_id(1), ContentAttributes::ALL););
    }

    storage.delete(content_id(1)).unwrap();
    assert_eq!(storage.content_count(), Ok(0));
    storage
        .create_place_holder(place_holder_id(1), content_id(1), 1)
        .unwrap();
    storage.delete_place_holder(place_holder_id(1)).unwrap();
    let result = storage.delete_place_holder(place_holder_id(1));
    assert_eq!(result, Err(ncm::PLACE_HOLDER_NOT_FOUND));
    storage
        .create_place_holder(place_holder_id(2), content_id(1), 1)
        .unwrap();
    storage.cleanup_all_place_holder().unwrap();
    assert_eq!(storage.has_place_holder(place_holder_id(2)), Ok(false));

    storage.disable_forcibly().unwrap();
    assert_eq!(storage.content_count(), Err(ncm::INVALID_CONTENT_STORAGE));
    assert_eq!(local.content_count(), Err(ncm::INVALID_CONTENT_STORAGE));
}

/// The versions between which the commands change.
const VERSIONS: [TargetFirmware; 9] = [
    TargetFirmware::V1_0_0,
    TargetFirmware::V2_0_0,
    TargetFirmware::V3_0_0,
    TargetFirmware::V8_0_0,
    TargetFirmware::V10_0_0,
    TargetFirmware::V15_0_0,
    TargetFirmware::V16_0_0,
    TargetFirmware::V17_0_0,
    TargetFirmware::V20_0_0,
];

fn test_long_lists(services: &Services) {
    let (storage, local) = open_storage(services);
    let id = |number: u32| [number.to_le_bytes(); 4].concat().try_into().unwrap();
    for number in 1..=300 {
        local
            .create_place_holder(PlaceHolderId(id(number)), ContentId(id(number)), 0)
            .unwrap();
    }
    let mut place_holders = vec![PlaceHolderId::INVALID; 600];
    let mut expected = place_holders.clone();
    assert_eq!(storage.list_place_holder(&mut place_holders), Ok(300));
    assert_eq!(local.list_place_holder(&mut expected), Ok(300));
    assert_eq!(place_holders, expected);
    for length in [0, 5, 299] {
        let result = storage.list_place_holder(&mut place_holders[..length]);
        assert_eq!(result, Err(ncm::BUFFER_INSUFFICIENT));
    }

    for number in 1..=300 {
        let content_id = ContentId(id(number));
        local
            .register(PlaceHolderId(id(number)), content_id)
            .unwrap();
    }
    let mut ids = vec![ContentId::INVALID; 600];
    let mut expected = ids.clone();
    for (offset, length) in [(0, 600), (0, 300), (0, 256), (20, 270), (299, 5), (300, 1)] {
        let count = local.list_content_id(&mut expected[..length], offset);
        let found = storage.list_content_id(&mut ids[..length], offset);
        assert_eq!(found, count);
        assert_eq!(ids[..count.unwrap()], expected[..count.unwrap()]);
    }
    assert_eq!(storage.list_content_id(&mut ids[..0], 0), Ok(0));
    let result = storage.list_content_id(&mut ids, -1);
    assert_eq!(result, Err(ncm::INVALID_OFFSET));
}

fn application(id: u64) -> ContentMetaKey {
    ContentMetaKey::application(ApplicationId(id), 3)
}

fn installed_meta(key: ContentMetaKey, contents: &[ContentInfo]) -> Vec<u8> {
    let header = ApplicationMetaExtendedHeader {
        patch_id: PatchId(key.id + 0x800),
        required_system_version: 77,
        required_application_version: 88,
    };
    let mut meta = PackagedMeta::new(key, &header);
    meta.content_metas = vec![ContentMetaInfo::zeroed(); 2];
    meta.contents = vec![packaged_content(0, 1, ContentType::PROGRAM); contents.len()];
    for (packaged, info) in meta.contents.iter_mut().zip(contents) {
        packaged.info = *info;
    }
    let meta = meta.build();
    let reader = PackagedContentMetaReader::new(&meta).unwrap();
    reader
        .to_content_meta(&content_info(99, 1, ContentType::META, 0))
        .unwrap()
}

fn test_database(services: &Services) {
    let firmware = ams_os::target_firmware();
    let (database, local) = open_database(services);
    let key = application(0x1_0000);
    let program = content_info(1, 5, ContentType::PROGRAM, 0);
    let control = content_info(2, 6, ContentType::CONTROL, 0);
    let meta = installed_meta(key, &[program, control]);
    database.set(key, &meta).unwrap();
    assert_same!(database, local: has(key); has(application(1)); size(key); size(application(1)););
    let mut buffer = vec![0; meta.len() + 1];
    assert_eq!(database.get(key, &mut buffer), Ok(meta.len()));
    assert_eq!(buffer[..meta.len()], meta);
    let mut buffer = [0; 0x20];
    assert_eq!(database.get(key, &mut buffer), Ok(0x20));
    assert_eq!(buffer, meta[..0x20]);
    let result = database.get(application(1), &mut buffer);
    assert_eq!(result, Err(ncm::CONTENT_META_NOT_FOUND));

    let mut infos = [ContentInfo::zeroed(); 4];
    assert_eq!(database.list_content_info(&mut infos, key, 0), Ok(3));
    assert_eq!(infos[1..3], [program, control]);
    assert_eq!(database.list_content_info(&mut infos, key, 2), Ok(1));
    assert_eq!(infos[0], control);
    let mut metas = [ContentMetaInfo::zeroed(); 4];
    assert_eq!(database.list_content_meta_info(&mut metas, key, 1), Ok(1));

    let other = application(0x2_0000);
    database.set(other, &installed_meta(other, &[])).unwrap();
    let mut keys = [ContentMetaKey::default(); 4];
    let count = database.list_all(&mut keys).unwrap();
    assert_eq!((count.written, count.total), (2, 2));
    assert_eq!(keys[..2], [key, other]);
    let count = database.list(
        &mut keys[..1],
        ContentMetaType::APPLICATION,
        ApplicationId::INVALID,
        0x1_0000,
        0x2_0000,
        ContentInstallType::FULL,
    );
    assert_eq!(
        count,
        Ok(ListCount {
            written: 1,
            total: 2
        })
    );
    let count = database.list(
        &mut keys,
        ContentMetaType::APPLICATION,
        ApplicationId(0x2_0000),
        0,
        u64::MAX,
        ContentInstallType::FULL,
    );
    assert_eq!(
        count,
        Ok(ListCount {
            written: 1,
            total: 1
        })
    );
    assert_eq!(keys[0], other);
    let mut applications = [ApplicationContentMetaKey::zeroed(); 3];
    let count = database.list_application(&mut applications, ContentMetaType::UNKNOWN);
    assert_eq!(
        count,
        Ok(ListCount {
            written: 2,
            total: 2
        })
    );
    assert_eq!(applications[1].application_id, ApplicationId(0x2_0000));

    assert_same!(database, local:
        content_id_by_type(key, ContentType::CONTROL);
        content_id_by_type(key, ContentType::DATA);
        latest_content_meta_key(0x1_0000);
        latest_content_meta_key(5);
        has_all(&[key, other]);
        has_all(&[]);
        has_all(&[&[key; 0x20][..], &[other, application(1)]].concat());
        has_all(&[key; 0x41]);
        required_system_version(key);
        patch_content_meta_id(key);
        has_content(key, content_id(2));
        has_content(key, content_id(3));
        attributes(key);
    );
    let ids = [content_id(1), content_id(3), content_id(2)];
    let mut orphaned = [false; 3];
    database.lookup_orphan_content(&mut orphaned, &ids).unwrap();
    assert_eq!(orphaned, [false, true, false]);

    if firmware >= TargetFirmware::V2_0_0 {
        assert_same!(database, local:
            required_application_version(key);
            required_application_version(ContentMetaKey::patch(PatchId(1), 1));
        );
    }
    if firmware >= TargetFirmware::V5_0_0 {
        assert_same!(database, local:
            content_id_by_type_and_id_offset(key, ContentType::PROGRAM, 0);
            content_id_by_type_and_id_offset(key, ContentType::PROGRAM, 1);
        );
    }
    if firmware >= TargetFirmware::V10_0_0 {
        assert_same!(database, local: count(); owner_application_id(key););
    }
    if firmware >= TargetFirmware::V15_0_0 {
        assert_same!(database, local:
            content_accessibilities(key);
            content_info_by_type(key, ContentType::PROGRAM);
            content_info_by_type_and_id_offset(key, ContentType::PROGRAM, 0);
            latest_program_info(ProgramId(0x1_0000));
            latest_data_info(DataId(0x1_0000));
        );
    }
    if firmware >= TargetFirmware::V17_0_0 {
        assert_same!(database, local: platform(key););
    }
    if firmware >= TargetFirmware::V20_0_0 {
        assert_same!(database, local: has_attributes(ContentMetaAttributes::all()););
    }

    database.commit().unwrap();
    database.remove(key).unwrap();
    assert_eq!(database.remove(key), Err(ncm::CONTENT_META_NOT_FOUND));
    database.disable_forcibly().unwrap();
    let error = Err(ncm::INVALID_CONTENT_META_DATABASE);
    assert_eq!(database.has(other), error);
    assert_eq!(local.has(other), error);
}

fn test_long_infos(services: &Services) {
    let (database, _) = open_database(services);
    let key = application(1);
    let contents: Vec<_> = (0..700)
        .map(|size| content_info(1, size, ContentType::PROGRAM, 0))
        .collect();
    let meta = installed_meta(key, &contents);
    database.set(key, &meta).unwrap();
    let mut infos = vec![ContentInfo::zeroed(); 1000];
    assert_eq!(database.list_content_info(&mut infos, key, 0), Ok(701));
    assert_eq!(infos[1..701], contents);
    assert_eq!(database.list_content_info(&mut infos, key, 101), Ok(600));
    assert_eq!(infos[..600], contents[100..]);
    assert_eq!(database.list_content_info(&mut infos, key, 701), Ok(0));
    let result = database.list_content_info(&mut infos, key, -1);
    assert_eq!(result, Err(ncm::INVALID_OFFSET));
}

/// Checks what the traits do not let programs do.
fn test_clients(services: &Services) {
    let is_first_version = ams_os::target_firmware() < TargetFirmware::V2_0_0;
    drop((open_storage(services), open_database(services)));
    let manager: ContentManagerClient<Session> = services.connect();
    let open_storage = || manager.open_content_storage(SD_CARD);
    let open_database = || manager.open_content_meta_database(SD_CARD);

    let database: ContentMetaDatabaseClient<_> = open_database().unwrap().unwrap();
    let ids = [content_id(1), content_id(2)];
    let mut orphaned = [7; 3];
    database.lookup_orphan_content(&mut orphaned, &ids).unwrap();
    assert_eq!(orphaned, [1; 3]);
    let result = database.lookup_orphan_content(&mut orphaned[..1], &ids);
    assert_eq!(result, Err(ncm::BUFFER_INSUFFICIENT));

    // Each session with a storage takes a place.
    let storages: Vec<ContentStorageClient<_>> =
        (0..4).map(|_| open_storage().unwrap().unwrap()).collect();
    assert_eq!(open_storage().err(), Some(ncm::ALLOCATION_FAILED));
    drop(storages);
    open_storage().unwrap().unwrap();

    if is_first_version {
        manager.close_content_storage_forcibly(SD_CARD).unwrap();
        manager
            .close_content_meta_database_forcibly(SD_CARD)
            .unwrap();
    } else {
        let other: ContentManagerClient<Session> = services.connect();
        let result = other.close_content_storage_forcibly(SD_CARD);
        assert_eq!(result, Err(svc::SESSION_CLOSED));
        manager.inactivate_content_storage(SD_CARD).unwrap();
        manager.inactivate_content_meta_database(SD_CARD).unwrap();
    }
    // The first version activates a storage when a program opens it.
    assert_eq!(open_storage().is_ok(), is_first_version);
    assert_eq!(
        database.has(application(1)),
        Err(ncm::INVALID_CONTENT_META_DATABASE)
    );
}

fn test_manager(services: &Services) {
    let firmware = ams_os::target_firmware();
    let manager: RemoteContentManager = services.connect();
    let error = ncm::UNKNOWN_STORAGE;
    assert_eq!(manager.create_content_storage(StorageId::NONE), Err(error));
    assert_eq!(manager.verify_content_storage(StorageId::NONE), Err(error));
    assert_eq!(
        manager.open_content_storage(StorageId::NONE).err(),
        Some(error)
    );
    let result = manager.open_content_meta_database(StorageId::NONE);
    assert_eq!(result.err(), Some(error));
    manager.create_content_meta_database(SD_CARD).unwrap();
    if firmware >= TargetFirmware::V2_0_0 {
        manager.create_content_storage(SD_CARD).unwrap();
        manager.activate_content_storage(SD_CARD).unwrap();
        manager.activate_content_meta_database(SD_CARD).unwrap();
        manager.open_content_storage(SD_CARD).unwrap();
        manager.open_content_meta_database(SD_CARD).unwrap();
        manager.inactivate_content_storage(SD_CARD).unwrap();
        manager.inactivate_content_meta_database(SD_CARD).unwrap();
    }
    manager.cleanup_content_meta_database(SD_CARD).unwrap();
    let result = manager.verify_content_meta_database(SD_CARD);
    assert_eq!(result, services.local.verify_content_meta_database(SD_CARD));
    if firmware >= TargetFirmware::V9_0_0 {
        manager.invalidate_rights_id_cache().unwrap();
    }
    if firmware >= TargetFirmware::V10_0_0 {
        let report = manager.memory_report().unwrap();
        assert_eq!(report.heap.total_free_size, 0x1234);
        assert_eq!(Ok(report), services.local.memory_report());
    }
    let result = manager.activate_fs_content_storage(ContentStorageId::SYSTEM);
    assert_eq!(
        result,
        services
            .local
            .activate_fs_content_storage(ContentStorageId::SYSTEM)
    );
}

#[test]
fn the_service_does_the_same_as_the_implementation() {
    for firmware in VERSIONS {
        for test in [test_manager, test_storage, test_database] {
            with_services(firmware, test);
        }
    }
    for firmware in [TargetFirmware::V1_0_0, TargetFirmware::V18_0_0] {
        with_services(firmware, test_clients);
    }
    with_services(TargetFirmware::V18_0_0, test_long_lists);
    with_services(TargetFirmware::V18_0_0, test_long_infos);
}
