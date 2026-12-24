// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The resolvers behind a server, over a content manager with files in memory.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use ams_fs::{BisPartitionId, ContentAttributes, ContentStorageId, FileSystem, SaveDataFlags};
use ams_fs_mock::MockFileSystem;
use ams_lr::interface::{
    ILocationResolverManager, LocationResolverClient, LocationResolverManagerClient,
};
use ams_lr::{
    AddOnContentLocationResolver, LocationResolver, LocationResolverManager,
    LocationResolverManagerService, Path, RegisteredLocationResolver, ResolverPools,
};
use ams_ncm::meta::ContentMetaHeader;
use ams_ncm::{
    ContentInfo, ContentManager, ContentManagerConfig, ContentMetaHeap, ContentMetaHeaps,
    ContentRoot, LocalContentManager, MemoryResourceState, Platform, RightsId, StoragePlatform,
    SystemSaveDataInfo,
};
use ams_ncm_types::{
    ApplicationId, ContentId, ContentMetaKey, ContentMetaType, ContentType, DataId, PlaceHolderId,
    ProgramId, StorageId,
};
use ams_os::set_target_firmware;
use ams_os::thread::{ThreadOptions, ThreadStorage};
use ams_results::{Result, fs, lr, ncm, svc};
use ams_sf::{Object, ServerManager, Session, TargetFirmware};
use ams_svc_user::simulation;
use bytemuck::{Zeroable, bytes_of};

const SD_CARD: StorageId = StorageId::SD_CARD;

/// Has one program and one add-on content on the SD card.
const PROGRAM: ProgramId = ProgramId(0x1_0000);
const DATA: DataId = DataId(0x1_1001);
const PROGRAM_PATH: &str =
    "@SdCardContent://registered/000000B8/11111111111111111111111111111111.nca";
const DATA_PATH: &str = "@SdCardContent://registered/0000003D/22222222222222222222222222222222.nca";

#[derive(Default)]
struct Console(Mutex<HashMap<u64, MockFileSystem>>);

impl Platform for Console {
    fn rights_id(&self, _: &Path, _: ContentAttributes) -> Result<RightsId> {
        Err(fs::TARGET_NOT_FOUND)
    }

    fn program_id(&self, _: &Path, _: ContentAttributes) -> Result<ProgramId> {
        Err(fs::TARGET_NOT_FOUND)
    }

    fn open_content_meta(&self, _: &Path, _: ContentAttributes) -> Result<Arc<dyn FileSystem>> {
        Err(fs::TARGET_NOT_FOUND)
    }

    fn is_development(&self) -> bool {
        false
    }
}

impl StoragePlatform for Console {
    fn open_content_storage(&self, id: ContentStorageId) -> Result<ContentRoot> {
        let mut file_systems = self.0.lock().unwrap();
        let files = file_systems.entry(id.0.into()).or_default().clone();
        let common_path = match id {
            ContentStorageId::SD_CARD => "@SdCardContent:/",
            _ => "@OtherContent:/",
        };
        let common_path = Path::from_static(common_path);
        ContentRoot::new(Arc::new(files), ams_fs::Path::ROOT, common_path)
    }

    fn open_game_card(&self) -> Result<ContentRoot> {
        Err(fs::GAME_CARD_PRECONDITION_VIOLATION)
    }

    fn open_partition(&self, _: BisPartitionId) -> Result<Arc<dyn FileSystem>> {
        Ok(Arc::new(MockFileSystem::new()))
    }

    fn is_signed_partition(&self, _: &dyn FileSystem) -> bool {
        false
    }

    fn open_save_data(&self, info: &SystemSaveDataInfo) -> Result<Arc<dyn FileSystem>> {
        let files = self.0.lock().unwrap().get(&info.id).cloned();
        Ok(Arc::new(files.ok_or(fs::TARGET_NOT_FOUND)?))
    }

    fn disable_auto_save_data_creation(&self) {}

    fn create_save_data(&self, info: &SystemSaveDataInfo, _: SaveDataFlags) -> Result {
        let mut file_systems = self.0.lock().unwrap();
        file_systems.insert(info.id, MockFileSystem::new());
        Ok(())
    }

    fn delete_save_data(&self, _: &SystemSaveDataInfo) -> Result {
        Ok(())
    }

    fn ensure_save_data_flags(&self, _: &SystemSaveDataInfo) -> Result {
        Ok(())
    }
}

fn leak<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

fn content_manager() -> Arc<dyn ContentManager> {
    let heap: &'static ContentMetaHeap = leak(ContentMetaHeap::new());
    heap.initialize(vec![0; 0x8_0000].leak());
    let heaps = ContentMetaHeaps {
        system: heap,
        game_card: heap,
        sd_and_user: heap,
        heap_state: MemoryResourceState::default,
    };
    let config = ContentManagerConfig::default();
    let manager = LocalContentManager::new(Arc::new(Console::default()), heaps, &config).unwrap();
    manager.create_content_storage(SD_CARD).unwrap();
    manager.create_content_meta_database(SD_CARD).unwrap();
    manager.activate_content_storage(SD_CARD).unwrap();
    manager.activate_content_meta_database(SD_CARD).unwrap();

    let database = manager.open_content_meta_database(SD_CARD).unwrap();
    let storage = manager.open_content_storage(SD_CARD).unwrap();
    let add = |number, key, content_type| {
        let content_id = ContentId([number; 16]);
        let place_holder_id = PlaceHolderId([number; 16]);
        storage
            .create_place_holder(place_holder_id, content_id, 1)
            .unwrap();
        storage.register(place_holder_id, content_id).unwrap();
        let header = ContentMetaHeader {
            content_count: 1,
            ..Zeroable::zeroed()
        };
        let attributes = ContentAttributes::empty();
        let content = ContentInfo::new(content_id, 1, attributes, content_type, 0);
        let value = [bytes_of(&header), bytes_of(&content)].concat();
        database.set(key, &value).unwrap();
    };
    let program = ContentMetaKey::new(PROGRAM.0, 1, ContentMetaType::SYSTEM_PROGRAM);
    add(0x11, program, ContentType::PROGRAM);
    let data = ContentMetaKey::new(DATA.0, 1, ContentMetaType::SYSTEM_DATA);
    add(0x22, data, ContentType::DATA);
    Arc::new(manager)
}

struct Service {
    server: &'static ServerManager<1, 16, 0x400>,
    object: Object<dyn ILocationResolverManager>,
    contents: Arc<dyn ContentManager>,
}

impl Service {
    fn connect<T: From<Session>>(&self) -> T {
        let session = self.server.connect(self.object.clone()).unwrap();
        Session::new(session).unwrap().into()
    }
}

fn with_service(firmware: TargetFirmware, test: fn(&Service)) {
    simulation::run(move || {
        set_target_firmware(firmware);
        let contents = content_manager();
        let pools = leak(ResolverPools::new());
        let service = LocationResolverManagerService::new(contents.clone(), pools);
        let server: &'static ServerManager<1, 16, 0x400> = leak(ServerManager::new());
        let storage = leak(ThreadStorage::<0x10000>::new());
        let thread = storage.spawn(&ThreadOptions::new("server", 16), || server.run());
        test(&Service {
            server,
            object: Object::from_static(leak(service)),
            contents,
        });
        server.request_stop();
        thread.unwrap().join();
    });
}

fn path(path: &'static str) -> Path {
    Path::from_static(path)
}

/// Runs a check for every kind of redirection that an application can have.
fn for_each_redirection(
    resolver: &LocationResolver,
    check: impl Fn(
        &dyn Fn(ProgramId) -> Result<Path>,
        &dyn Fn(&Path, ProgramId, ProgramId) -> Result,
        &dyn Fn(ProgramId) -> Result,
        ams_results::Error,
    ),
) {
    check(
        &|id| resolver.resolve_application_control_path(id),
        &|path, id, owner| resolver.redirect_application_control_path(path, id, owner),
        &|id| resolver.erase_application_control_redirection(id),
        lr::CONTROL_NOT_FOUND,
    );
    check(
        &|id| resolver.resolve_application_html_document_path(id),
        &|path, id, owner| resolver.redirect_application_html_document_path(path, id, owner),
        &|id| resolver.erase_application_html_document_redirection(id),
        lr::HTML_DOCUMENT_NOT_FOUND,
    );
    check(
        &|id| resolver.resolve_application_legal_information_path(id),
        &|path, id, owner| resolver.redirect_application_legal_information_path(path, id, owner),
        &|id| resolver.erase_application_legal_information_redirection(id),
        lr::LEGAL_INFORMATION_NOT_FOUND,
    );
    // This one also finds the redirections of normal programs.
    if ams_os::target_firmware() >= TargetFirmware::V7_0_0 {
        check(
            &|id| resolver.resolve_program_path_for_debug(id),
            &|path, id, owner| {
                resolver.redirect_application_program_path_for_debug(path, id, owner)
            },
            &|id| resolver.erase_program_redirection_for_debug(id),
            lr::DEBUG_PROGRAM_NOT_FOUND,
        );
    }
    check(
        &|id| resolver.resolve_program_path(id),
        &|path, id, owner| resolver.redirect_application_program_path(path, id, owner),
        &|id| resolver.erase_program_redirection(id),
        lr::PROGRAM_NOT_FOUND,
    );
}

const FIRST: ProgramId = ProgramId(1);
const SECOND: ProgramId = ProgramId(2);

fn test_redirections(service: &Service) {
    let firmware = ams_os::target_firmware();
    let manager: LocationResolverManager = service.connect();
    for storage_id in [SD_CARD, StorageId::HOST] {
        let resolver = manager.open_location_resolver(storage_id).unwrap();
        for_each_redirection(&resolver, |resolve, redirect, erase, error| {
            assert_eq!(resolve(FIRST), Err(error));
            redirect(&path("old"), FIRST, SECOND).unwrap();
            redirect(&path("new"), FIRST, FIRST).unwrap();
            redirect(&path("other"), SECOND, SECOND).unwrap();
            assert_eq!(resolve(FIRST), Ok(path("new")));
            assert_eq!(resolve(SECOND), Ok(path("other")));
            erase(FIRST).unwrap();
            assert_eq!(resolve(FIRST), Err(error));
            redirect(&path("new"), FIRST, FIRST).unwrap();
        });

        // Older versions remove all of them, and newer ones look at the owners.
        let third = ProgramId(3);
        resolver
            .redirect_program_path(&path("system"), third)
            .unwrap();
        resolver.clear_application_redirection(&[SECOND]).unwrap();
        let has_owners = firmware >= TargetFirmware::V9_0_0;
        for_each_redirection(&resolver, |resolve, _, _, error| {
            assert_eq!(resolve(FIRST), Err(error));
            let expected = if has_owners {
                Ok(path("other"))
            } else {
                Err(error)
            };
            assert_eq!(resolve(SECOND), expected);
        });
        let expected = if has_owners {
            Err(lr::PROGRAM_NOT_FOUND)
        } else {
            Ok(path("system"))
        };
        assert_eq!(resolver.resolve_program_path(third), expected);

        resolver.refresh().unwrap();
        for_each_redirection(&resolver, |resolve, _, _, error| {
            assert_eq!(resolve(SECOND), Err(error));
        });
    }
}

fn test_contents(service: &Service) {
    let manager: LocationResolverManager = service.connect();
    let resolver = manager.open_location_resolver(SD_CARD).unwrap();
    assert_eq!(
        resolver.resolve_program_path(PROGRAM),
        Ok(path(PROGRAM_PATH))
    );
    assert_eq!(
        resolver.resolve_program_path_for_debug(PROGRAM),
        Ok(path(PROGRAM_PATH))
    );
    assert_eq!(resolver.resolve_data_path(DATA), Ok(path(DATA_PATH)));
    assert_eq!(
        resolver.resolve_data_path(DataId(1)),
        Err(ncm::CONTENT_META_NOT_FOUND)
    );

    // Each kind of program has its own redirections, but the normal ones count for both.
    resolver
        .redirect_program_path(&path("normal"), PROGRAM)
        .unwrap();
    assert_eq!(
        resolver.resolve_program_path_for_debug(PROGRAM),
        Ok(path("normal"))
    );
    resolver
        .redirect_program_path_for_debug(&path("debug"), PROGRAM)
        .unwrap();
    assert_eq!(
        resolver.resolve_program_path_for_debug(PROGRAM),
        Ok(path("debug"))
    );
    assert_eq!(resolver.resolve_program_path(PROGRAM), Ok(path("normal")));

    // All clients share a resolver.
    let other = manager.open_location_resolver(SD_CARD).unwrap();
    assert_eq!(other.resolve_program_path(PROGRAM), Ok(path("normal")));
    manager.refresh_location_resolver(SD_CARD).unwrap();
    assert_eq!(
        resolver.resolve_program_path(PROGRAM),
        Ok(path(PROGRAM_PATH))
    );

    let host = manager.open_location_resolver(StorageId::HOST).unwrap();
    assert_eq!(host.resolve_data_path(DATA), Err(lr::DATA_NOT_FOUND));
    host.redirect_program_path(&path("host"), PROGRAM).unwrap();
    assert_eq!(
        host.resolve_program_path_for_debug(PROGRAM),
        Ok(path("host"))
    );
    // This does nothing for a computer.
    manager.refresh_location_resolver(StorageId::HOST).unwrap();
    assert_eq!(host.resolve_program_path(PROGRAM), Ok(path("host")));

    let result = manager.refresh_location_resolver(StorageId::BUILT_IN_USER);
    assert_eq!(result, Err(lr::UNKNOWN_STORAGE_ID));
    let result = manager.open_location_resolver(StorageId::NONE);
    assert_eq!(result.err(), Some(ncm::UNKNOWN_STORAGE));
    let result = manager.open_location_resolver(StorageId::GAME_CARD);
    let error = ncm::GAME_CARD_CONTENT_META_DATABASE_NOT_ACTIVE;
    assert_eq!(result.err(), Some(error));

    // The redirections stay when the storage is gone.
    resolver
        .redirect_program_path(&path("normal"), PROGRAM)
        .unwrap();
    service
        .contents
        .inactivate_content_meta_database(SD_CARD)
        .unwrap();
    manager.refresh_location_resolver(SD_CARD).unwrap();
    assert_eq!(resolver.resolve_program_path(PROGRAM), Ok(path("normal")));
    let error = ncm::SD_CARD_CONTENT_META_DATABASE_NOT_ACTIVE;
    assert_eq!(resolver.refresh(), Err(error));
}

fn test_disabled_resolvers(service: &Service) {
    let manager: LocationResolverManager = service.connect();
    let sd_card = manager.open_location_resolver(SD_CARD).unwrap();
    let host = manager.open_location_resolver(StorageId::HOST).unwrap();
    for storage_id in [StorageId::ANY, StorageId::NONE] {
        let result = manager.set_enabled(&[StorageId::GAME_CARD, storage_id]);
        assert_eq!(result, Err(lr::UNKNOWN_STORAGE_ID));
    }
    assert_eq!(
        sd_card.resolve_program_path(PROGRAM),
        Ok(path(PROGRAM_PATH))
    );

    manager.set_enabled(&[StorageId::BUILT_IN_SYSTEM]).unwrap();
    assert_eq!(
        sd_card.resolve_program_path(PROGRAM),
        Err(lr::PROGRAM_NOT_FOUND)
    );
    assert_eq!(sd_card.resolve_data_path(DATA), Err(lr::DATA_NOT_FOUND));
    let result = sd_card.resolve_program_path_for_debug(PROGRAM);
    assert_eq!(result, Err(lr::DEBUG_PROGRAM_NOT_FOUND));
    for resolver in [&sd_card, &host] {
        resolver
            .redirect_program_path(&path("path"), PROGRAM)
            .unwrap();
        assert_eq!(resolver.resolve_program_path(PROGRAM), Ok(path("path")));
    }
    let result = sd_card.resolve_program_path_for_debug(PROGRAM);
    assert_eq!(result, Err(lr::DEBUG_PROGRAM_NOT_FOUND));
    let result = host.resolve_program_path_for_debug(PROGRAM);
    assert_eq!(result, Ok(path("path")));

    // Resolvers that open later follow the same setting.
    let system = manager
        .open_location_resolver(StorageId::BUILT_IN_SYSTEM)
        .unwrap();
    assert_eq!(
        system.resolve_data_path(DATA),
        Err(ncm::CONTENT_META_NOT_FOUND)
    );
    system.disable().unwrap();
    assert_eq!(system.resolve_data_path(DATA), Err(lr::DATA_NOT_FOUND));
}

fn test_registered_programs(service: &Service) {
    let has_owners = ams_os::target_firmware() >= TargetFirmware::V9_0_0;
    let manager: LocationResolverManager = service.connect();
    let resolver: RegisteredLocationResolver = manager.open_registered_location_resolver().unwrap();
    let error = Err(lr::PROGRAM_NOT_FOUND);
    assert_eq!(resolver.resolve_program_path(FIRST), error);
    resolver
        .register_program_path(&path("first"), FIRST, FIRST)
        .unwrap();
    resolver
        .redirect_program_path(&path("redirected"), FIRST, FIRST)
        .unwrap();
    assert_eq!(resolver.resolve_program_path(FIRST), Ok(path("redirected")));
    resolver.refresh().unwrap();
    assert_eq!(resolver.resolve_program_path(FIRST), Ok(path("first")));
    resolver.unregister_program_path(FIRST).unwrap();
    assert_eq!(resolver.resolve_program_path(FIRST), error);

    let error = Err(lr::HTML_DOCUMENT_NOT_FOUND);
    assert_eq!(resolver.resolve_html_document_path(FIRST), error);
    resolver
        .register_html_document_path(&path("first"), FIRST, FIRST)
        .unwrap();
    resolver
        .redirect_html_document_path(&path("redirected"), FIRST, SECOND)
        .unwrap();
    resolver
        .register_html_document_path(&path("second"), SECOND, SECOND)
        .unwrap();
    assert_eq!(
        resolver.resolve_html_document_path(FIRST),
        Ok(path("redirected"))
    );
    if has_owners {
        resolver.refresh_excluding(&[SECOND]).unwrap();
        assert_eq!(
            resolver.resolve_html_document_path(FIRST),
            Ok(path("redirected"))
        );
        assert_eq!(
            resolver.resolve_html_document_path(SECOND),
            Ok(path("second"))
        );
        // Without programs, what others registered stays.
        resolver.refresh_excluding(&[]).unwrap();
        assert_eq!(resolver.resolve_html_document_path(FIRST), error);
        assert_eq!(
            resolver.resolve_html_document_path(SECOND),
            Ok(path("second"))
        );
    }
    resolver.unregister_html_document_path(SECOND).unwrap();
    assert_eq!(resolver.resolve_html_document_path(SECOND), error);

    // One more than there is room for removes all others.
    let capacity = if has_owners { 0x20 } else { 0x10 };
    for id in 1..=capacity {
        resolver
            .register_program_path(&path("path"), ProgramId(id), FIRST)
            .unwrap();
    }
    resolver
        .register_program_path(&path("new"), FIRST, FIRST)
        .unwrap();
    assert_eq!(resolver.resolve_program_path(SECOND), Ok(path("path")));
    let last = ProgramId(capacity + 1);
    resolver
        .register_program_path(&path("last"), last, FIRST)
        .unwrap();
    assert_eq!(resolver.resolve_program_path(last), Ok(path("last")));
    assert_eq!(
        resolver.resolve_program_path(SECOND),
        Err(lr::PROGRAM_NOT_FOUND)
    );
}

fn test_add_on_contents(service: &Service) {
    let firmware = ams_os::target_firmware();
    let manager: LocationResolverManager = service.connect();
    let resolver: AddOnContentLocationResolver =
        manager.open_add_on_content_location_resolver().unwrap();
    let error = Err(lr::ADD_ON_CONTENT_NOT_FOUND);
    assert_eq!(resolver.resolve_add_on_content_path(DATA), error);
    let (first, second) = (ApplicationId(1), ApplicationId(2));
    let register = |id: DataId, application_id| {
        resolver.register_add_on_content_storage(id, application_id, SD_CARD)
    };
    register(DATA, first).unwrap();
    assert_eq!(
        resolver.resolve_add_on_content_path(DATA),
        Ok(path(DATA_PATH))
    );
    register(DataId(1), second).unwrap();
    let result = resolver.resolve_add_on_content_path(DataId(1));
    assert_eq!(result, Err(ncm::CONTENT_META_NOT_FOUND));
    resolver.unregister_all_add_on_content_path().unwrap();
    assert_eq!(resolver.resolve_add_on_content_path(DATA), error);

    let capacity = match firmware {
        version if version >= TargetFirmware::V12_0_0 => 8,
        version if version >= TargetFirmware::V9_0_0 => 2,
        _ => 0x800,
    };
    for id in 1..=capacity {
        register(DataId(id), second).unwrap();
    }
    assert_eq!(register(DATA, first), Err(lr::TOO_MANY_REGISTERED_PATHS));
    if firmware < TargetFirmware::V9_0_0 {
        return;
    }
    resolver
        .unregister_application_add_on_content(second)
        .unwrap();
    register(DATA, first).unwrap();
    resolver
        .refresh_application_add_on_content(&[first])
        .unwrap();
    assert_eq!(
        resolver.resolve_add_on_content_path(DATA),
        Ok(path(DATA_PATH))
    );
    if firmware < TargetFirmware::V15_0_0 {
        resolver
            .refresh_application_add_on_content(&[second])
            .unwrap();
        assert_eq!(resolver.resolve_add_on_content_path(DATA), error);
        return;
    }

    let paths = resolver.registered_add_on_content_paths(DATA);
    assert_eq!(paths, Ok([path(DATA_PATH), Path::EMPTY]));
    let (one, two) = (path("one"), path("two"));
    resolver
        .register_add_on_content_paths(DATA, second, &one, &two)
        .unwrap();
    // The storage has priority for one command, and the paths for the other one.
    assert_eq!(
        resolver.resolve_add_on_content_path(DATA),
        Ok(path(DATA_PATH))
    );
    assert_eq!(
        resolver.registered_add_on_content_paths(DATA),
        Ok([one, two])
    );
    resolver
        .unregister_application_add_on_content(first)
        .unwrap();
    assert_eq!(resolver.resolve_add_on_content_path(DATA), Ok(one));
    resolver
        .register_add_on_content_path(DATA, second, &two)
        .unwrap();
    assert_eq!(
        resolver.registered_add_on_content_paths(DATA),
        Ok([two, Path::EMPTY])
    );
    let result = resolver.register_add_on_content_path(DATA, second, &Path::EMPTY);
    assert_eq!(result, Err(lr::INVALID_PATH));
    for id in 1..=7 {
        resolver
            .register_add_on_content_path(DataId(id), first, &one)
            .unwrap();
    }
    let result = resolver.register_add_on_content_path(DATA, second, &Path::EMPTY);
    assert_eq!(result, Err(lr::TOO_MANY_REGISTERED_PATHS));
    resolver
        .refresh_application_add_on_content(&[second])
        .unwrap();
    assert_eq!(
        resolver.registered_add_on_content_paths(DataId(1)).err(),
        error.err()
    );
    assert_eq!(resolver.resolve_add_on_content_path(DATA), Ok(two));
}

#[test]
fn resolvers_find_redirections_and_contents() {
    for firmware in [
        TargetFirmware::V5_0_0,
        TargetFirmware::V8_1_1,
        TargetFirmware::V9_0_0,
        TargetFirmware::V20_0_0,
    ] {
        with_service(firmware, test_redirections);
    }
    with_service(TargetFirmware::V20_0_0, test_contents);
    with_service(TargetFirmware::V20_0_0, test_disabled_resolvers);
    for firmware in [TargetFirmware::V8_1_1, TargetFirmware::V9_0_0] {
        with_service(firmware, test_registered_programs);
    }
    for firmware in [
        TargetFirmware::V8_1_1,
        TargetFirmware::V9_0_0,
        TargetFirmware::V12_0_0,
        TargetFirmware::V15_0_0,
    ] {
        with_service(firmware, test_add_on_contents);
    }
    with_service(TargetFirmware::V1_0_0, test_first_version);
}

/// 1.0.0 has fewer commands.
fn test_first_version(service: &Service) {
    let manager: LocationResolverManagerClient<Session> = service.connect();
    // Unknown commands end a session.
    let other: LocationResolverManagerClient<Session> = service.connect();
    let result = other.open_add_on_content_location_resolver();
    assert_eq!(result.err(), Some(svc::SESSION_CLOSED));
    let resolver: LocationResolverClient<_> =
        manager.open_location_resolver(SD_CARD).unwrap().unwrap();
    let mut found = Path::EMPTY;
    resolver.resolve_program_path(&mut found, PROGRAM).unwrap();
    assert_eq!(found, path(PROGRAM_PATH));
    let result = resolver.erase_program_redirection(PROGRAM);
    assert_eq!(result, Err(svc::SESSION_CLOSED));
}
