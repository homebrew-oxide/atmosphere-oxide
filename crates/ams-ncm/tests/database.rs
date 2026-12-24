// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

mod common;

use std::sync::Arc;

use ams_fs::Path;
use ams_ncm::database::*;
use ams_ncm::meta::{
    AddOnContentMetaExtendedHeader, ApplicationMetaExtendedHeader, PackagedContentMetaReader,
    PatchMetaExtendedHeader,
};
use ams_ncm::{
    ContentInfo, ContentMetaAttributes, ContentMetaDatabase, ContentMetaHeap, ContentMetaInfo,
    ListCount,
};
use ams_ncm_types::{
    ApplicationContentMetaKey, ApplicationId, ContentId, ContentInstallType, ContentMetaKey,
    ContentMetaPlatform, ContentMetaType, ContentType, DataPatchId, PatchId,
};
use ams_os::set_target_firmware;
use ams_results::{Result, fs, kvdb, ncm};
use ams_sf::TargetFirmware;
use common::files::MemoryFileSystem;
use common::{PackagedMeta, content_id, content_info, meta_heap, packaged_content};

const APPLICATION: ApplicationId = ApplicationId(0x0100_0000_0001_0000);
const PATCH: PatchId = PatchId(0x0100_0000_0001_0800);
const ADD_ON_CONTENT: u64 = 0x0100_0000_0001_1001;
const PROGRAM: u64 = 0x0100_0000_0000_0012;

const DIRECTORY: Path<'static> = Path::from_static("/meta");
const FILE: &str = "/meta/imkvdb.arc";

fn application() -> ContentMetaKey {
    ContentMetaKey::application(APPLICATION, 0)
}

fn patch(version: u32) -> ContentMetaKey {
    ContentMetaKey::patch(PATCH, version)
}

fn add_on_content() -> ContentMetaKey {
    ContentMetaKey::new(ADD_ON_CONTENT, 1, ContentMetaType::ADD_ON_CONTENT)
}

fn system_program(version: u32) -> ContentMetaKey {
    ContentMetaKey::new(PROGRAM, version, ContentMetaType::SYSTEM_PROGRAM)
}

fn application_meta() -> PackagedMeta {
    let mut meta = PackagedMeta::new(
        application(),
        &ApplicationMetaExtendedHeader {
            patch_id: PATCH,
            required_system_version: 11,
            required_application_version: 12,
        },
    );
    meta.contents = vec![
        packaged_content(1, 0x100, ContentType::PROGRAM),
        packaged_content(2, 0x200, ContentType::CONTROL),
    ];
    meta.contents[0].info.id_offset = 3;
    meta
}

fn patch_meta(version: u32) -> PackagedMeta {
    let mut meta = PackagedMeta::new(
        patch(version),
        &PatchMetaExtendedHeader {
            application_id: APPLICATION,
            required_system_version: 21,
            ..Default::default()
        },
    );
    meta.contents = vec![packaged_content(3, 0x300, ContentType::PROGRAM)];
    meta
}

fn add_on_content_meta() -> PackagedMeta {
    let mut meta = PackagedMeta::new(
        add_on_content(),
        &AddOnContentMetaExtendedHeader {
            application_id: APPLICATION,
            required_application_version: 31,
            content_accessibilities: 1,
            data_patch_id: DataPatchId(32),
            ..Default::default()
        },
    );
    meta.contents = vec![packaged_content(4, 0x400, ContentType::DATA)];
    meta
}

fn system_program_meta(version: u32, attributes: ContentMetaAttributes) -> PackagedMeta {
    let mut meta = PackagedMeta::new(system_program(version), &[0_u8; 0]);
    meta.header.attributes = attributes;
    meta.header.platform = ContentMetaPlatform(1);
    meta.content_metas = (0..3)
        .map(|id| {
            let attributes = ContentMetaAttributes::empty();
            ContentMetaInfo::new(id, 0, ContentMetaType::SYSTEM_DATA, attributes)
        })
        .collect();
    meta
}

/// Installs a package whose own content has this number.
fn add(database: &dyn ContentMetaDatabase, package: &PackagedMeta, number: u8) {
    let data = package.build();
    let reader = PackagedContentMetaReader::new(&data).unwrap();
    let info = content_info(number, 0x10, ContentType::META, 0);
    let meta = reader.to_content_meta(&info).unwrap();
    database.set(reader.key(), &meta).unwrap();
}

fn add_everything(database: &dyn ContentMetaDatabase) {
    add(database, &application_meta(), 0xA0);
    add(database, &patch_meta(1), 0xA1);
    add(database, &patch_meta(2), 0xA2);
    add(database, &add_on_content_meta(), 0xA3);
    let attributes = ContentMetaAttributes::REBOOTLESS;
    add(database, &system_program_meta(4, attributes), 0xA4);
}

fn save_data() -> MemoryFileSystem {
    set_target_firmware(TargetFirmware::V9_0_0);
    let files = MemoryFileSystem::new();
    files.create_directories("/meta");
    ams_fs::FileSystem::commit(&files).unwrap();
    files
}

fn open(files: &MemoryFileSystem) -> Result<LocalContentMetaDatabase> {
    open_in(files, meta_heap(0x4_0000))
}

fn open_in(
    files: &MemoryFileSystem,
    heap: &'static ContentMetaHeap,
) -> Result<LocalContentMetaDatabase> {
    let files = Arc::new(files.clone());
    let mut store = ContentMetaStore::open_in(files.clone(), DIRECTORY, 0x20, heap)?;
    store.load()?;
    Ok(LocalContentMetaDatabase::new(store, files))
}

fn in_memory() -> LocalContentMetaDatabase {
    set_target_firmware(TargetFirmware::V9_0_0);
    LocalContentMetaDatabase::in_memory(
        ContentMetaStore::new_in(0x20, meta_heap(0x4_0000)).unwrap(),
    )
}

fn list(database: &dyn ContentMetaDatabase, min: u64, max: u64) -> Vec<ContentMetaKey> {
    let mut keys = [ContentMetaKey::default(); 8];
    let count = database
        .list(
            &mut keys,
            ContentMetaType::UNKNOWN,
            ApplicationId::INVALID,
            min,
            max,
            ContentInstallType::UNKNOWN,
        )
        .unwrap();
    assert_eq!(count.written, count.total);
    keys[..count.written].to_vec()
}

#[test]
fn keys_have_values() {
    let database = open(&save_data()).unwrap();
    let key = application();
    assert_eq!(database.has(key), Ok(false));
    assert_eq!(database.get(key, &mut []), Err(ncm::CONTENT_META_NOT_FOUND));
    assert_eq!(database.remove(key), Err(ncm::CONTENT_META_NOT_FOUND));
    assert_eq!(database.size(key), Err(ncm::CONTENT_META_NOT_FOUND));

    database.set(key, b"0123456789").unwrap();
    let mut value = [0; 4];
    assert_eq!(database.get(key, &mut value), Ok(4));
    assert_eq!(&value, b"0123");
    assert_eq!(database.size(key), Ok(10));
    assert_eq!(database.count(), Ok(1));
    assert_eq!(database.has_all(&[key]), Ok(true));
    assert_eq!(database.has_all(&[key, patch(1)]), Ok(false));
    database.remove(key).unwrap();
    assert_eq!(database.has(key), Ok(false));
}

#[test]
fn contents_belong_to_the_first_key_that_matches() {
    let database = open(&save_data()).unwrap();
    add_everything(&database);

    let id = |key, content_type| database.content_id_by_type(key, content_type);
    assert_eq!(id(application(), ContentType::CONTROL), Ok(content_id(2)));
    assert_eq!(id(patch(1), ContentType::META), Ok(content_id(0xA1)));
    assert_eq!(id(patch(2), ContentType::META), Ok(content_id(0xA2)));
    // The key without a type is before all others of its version.
    let any = ContentMetaKey::unknown_type(PATCH.0, 0);
    assert_eq!(id(any, ContentType::META), Ok(content_id(0xA1)));
    assert_eq!(
        id(patch(3), ContentType::META),
        Err(ncm::CONTENT_META_NOT_FOUND)
    );
    assert_eq!(
        id(application(), ContentType::DATA),
        Err(ncm::CONTENT_NOT_FOUND)
    );
    assert_eq!(
        id(ContentMetaKey::unknown_type(u64::MAX, 0), ContentType::META),
        Err(ncm::CONTENT_META_NOT_FOUND)
    );

    let with_offset = |id_offset| {
        database.content_id_by_type_and_id_offset(application(), ContentType::PROGRAM, id_offset)
    };
    assert_eq!(with_offset(3), Ok(content_id(1)));
    assert_eq!(with_offset(0), Err(ncm::CONTENT_NOT_FOUND));
    let info = database
        .content_info_by_type(application(), ContentType::CONTROL)
        .unwrap();
    assert_eq!(info.size(), 0x200);
    assert_eq!(database.latest_program(PATCH.into()), Ok(content_id(3)));
}

#[test]
fn contents_are_listed_from_an_offset() {
    let database = open(&save_data()).unwrap();
    add_everything(&database);

    let mut infos = [ContentInfo::default(); 2];
    let mut ids = |offset| {
        let count = database.list_content_info(&mut infos, application(), offset)?;
        let ids = infos[..count].iter().map(|info| info.content_id);
        Ok::<_, ams_results::Error>(ids.collect::<Vec<_>>())
    };
    assert_eq!(ids(0).unwrap(), [0xA0, 1].map(content_id));
    assert_eq!(ids(2).unwrap(), [content_id(2)]);
    assert_eq!(ids(3).unwrap(), []);
    assert_eq!(ids(-1), Err(ncm::INVALID_OFFSET));

    let mut infos = [ContentMetaInfo::default(); 8];
    assert_eq!(
        database.list_content_meta_info(&mut infos, system_program(4), 1),
        Ok(2)
    );
    assert_eq!(infos[0].id, 1);
    assert_eq!(
        database.list_content_meta_info(&mut infos, system_program(5), 0),
        Err(ncm::CONTENT_META_NOT_FOUND)
    );
    assert_eq!(database.has_content(application(), content_id(2)), Ok(true));
    assert_eq!(
        database.has_content(application(), content_id(3)),
        Ok(false)
    );
}

#[test]
fn keys_are_listed_with_filters() {
    let database = open(&save_data()).unwrap();
    add_everything(&database);
    let all = [
        system_program(4),
        application(),
        patch(1),
        patch(2),
        add_on_content(),
    ];
    assert_eq!(list(&database, 0, u64::MAX), all);
    assert_eq!(list(&database, APPLICATION.0, PATCH.0), all[1..4]);

    let count = |content_type, application_id, install_type| {
        let mut keys = [ContentMetaKey::default(); 1];
        database
            .list(
                &mut keys,
                content_type,
                application_id,
                0,
                u64::MAX,
                install_type,
            )
            .unwrap()
    };
    let unknown = ContentInstallType::UNKNOWN;
    assert_eq!(
        count(ContentMetaType::PATCH, ApplicationId::INVALID, unknown),
        ListCount {
            written: 1,
            total: 2
        }
    );
    // Programs of the system belong to no application, and stay.
    let other = ApplicationId(5);
    assert_eq!(
        count(ContentMetaType::UNKNOWN, APPLICATION, unknown).total,
        5
    );
    assert_eq!(count(ContentMetaType::UNKNOWN, other, unknown).total, 1);
    assert_eq!(
        count(
            ContentMetaType::UNKNOWN,
            ApplicationId::INVALID,
            ContentInstallType::FRAGMENT_ONLY
        )
        .total,
        0
    );

    let mut keys = [ApplicationContentMetaKey::default(); 8];
    let listed = database
        .list_application(&mut keys, ContentMetaType::UNKNOWN)
        .unwrap();
    assert_eq!(listed.total, 4);
    let keys = &keys[..listed.written];
    assert!(keys.iter().all(|key| key.application_id == APPLICATION));
    assert!(keys.iter().map(|key| key.key).eq(all[1..].iter().copied()));
}

#[test]
fn latest_keys_are_complete_installations() {
    let fragment = |version| {
        ContentMetaKey::with_install_type(
            PATCH.0,
            version,
            ContentMetaType::PATCH,
            ContentInstallType::FRAGMENT_ONLY,
        )
    };
    let (saved, memory) = (open(&save_data()).unwrap(), in_memory());
    for database in [&saved, &memory] {
        assert_eq!(
            database.latest_content_meta_key(PATCH.0),
            Err(ncm::CONTENT_META_NOT_FOUND)
        );
        add_everything(database);
        assert_eq!(database.latest_content_meta_key(PATCH.0), Ok(patch(2)));
        database.set(fragment(3), b"").unwrap();
    }
    assert_eq!(saved.latest_content_meta_key(PATCH.0), Ok(patch(2)));
    assert_eq!(memory.latest_content_meta_key(PATCH.0), Ok(fragment(3)));
}

#[test]
fn extended_headers_depend_on_the_type() {
    let database = open(&save_data()).unwrap();
    add_everything(&database);
    let invalid = Err(ncm::INVALID_CONTENT_META_KEY);

    assert_eq!(database.required_system_version(application()), Ok(11));
    assert_eq!(database.required_system_version(patch(1)), Ok(21));
    assert_eq!(
        database.required_system_version(patch(9)),
        Err(ncm::CONTENT_META_NOT_FOUND)
    );
    assert_eq!(database.required_system_version(add_on_content()), invalid);

    assert_eq!(database.required_application_version(application()), Ok(12));
    assert_eq!(
        database.required_application_version(add_on_content()),
        Ok(31)
    );
    assert_eq!(database.required_application_version(patch(1)), invalid);

    assert_eq!(database.patch_id(application()), Ok(PATCH));
    assert_eq!(
        database.data_patch_id(add_on_content()),
        Ok(DataPatchId(32))
    );
    assert_eq!(
        database.patch_content_meta_id(patch(1)),
        Err(ncm::INVALID_CONTENT_META_KEY)
    );
    let mut old = add_on_content_meta();
    old.extended_header.truncate(0x10);
    add(&database, &old, 0xA3);
    assert_eq!(
        database.patch_content_meta_id(add_on_content()),
        Err(ncm::INVALID_ADD_ON_CONTENT_META_EXTENDED_HEADER)
    );

    let missing = ContentMetaKey::application(ApplicationId(7), 0);
    assert_eq!(database.owner_application_id(missing), Ok(ApplicationId(7)));
    for key in [patch(1), add_on_content()] {
        assert_eq!(database.owner_application_id(key), Ok(APPLICATION));
    }
    assert_eq!(
        database.owner_application_id(system_program(4)),
        Err(ncm::INVALID_CONTENT_META_KEY)
    );
    assert_eq!(database.content_accessibilities(add_on_content()), Ok(1));
    assert_eq!(
        database.content_accessibilities(patch(1)),
        Err(ncm::INVALID_CONTENT_META_KEY)
    );

    let rebootless = ContentMetaAttributes::REBOOTLESS;
    assert_eq!(database.attributes(system_program(4)), Ok(rebootless));
    assert_eq!(
        database.platform(system_program(4)),
        Ok(ContentMetaPlatform(1))
    );
    assert_eq!(
        database.has_attributes(rebootless | ContentMetaAttributes::COMPACTED),
        Ok(rebootless)
    );
}

#[test]
fn contents_without_a_content_meta_are_orphans() {
    let database = open(&save_data()).unwrap();
    add_everything(&database);
    let ids = [1, 0x77, 0xA4, 4].map(content_id);
    let mut orphaned = [false; 5];
    database.lookup_orphan_content(&mut orphaned, &ids).unwrap();
    assert_eq!(orphaned, [false, true, false, false, true]);
    assert_eq!(
        database.lookup_orphan_content(&mut orphaned[..3], &ids),
        Err(ncm::BUFFER_INSUFFICIENT)
    );
    assert_eq!(
        in_memory().lookup_orphan_content(&mut orphaned, &ids),
        Err(ncm::INVALID_CONTENT_META_DATABASE)
    );
}

#[test]
fn only_commits_are_permanent() {
    let files = save_data();
    let database = open(&files).unwrap();
    add_everything(&database);
    database.commit().unwrap();
    database.remove(application()).unwrap();
    files.restart();

    let database = open(&files).unwrap();
    assert_eq!(database.count(), Ok(5));
    assert_eq!(database.required_system_version(application()), Ok(11));

    let memory = in_memory();
    add_everything(&memory);
    memory.commit().unwrap();
}

#[test]
fn failures_during_a_commit_keep_the_old_entries() {
    let files = save_data();
    let database = open(&files).unwrap();
    add(&database, &application_meta(), 0xA0);
    database.commit().unwrap();

    let before = files.changes();
    database.commit().unwrap();
    let steps = files.changes() - before;
    assert!(steps >= 4, "a commit writes, deletes, renames and commits");

    for step in 0..steps {
        let database = open(&files).unwrap();
        add(&database, &patch_meta(1), 0xA1);
        files.fail_after(step, fs::NOT_ENOUGH_FREE_SPACE_SD_CARD);
        // The old file can be gone already, and then only the commit fails.
        assert!(database.commit().is_err(), "{step}");
        assert_eq!(database.count(), Ok(2), "{step}");

        files.restart();
        let database = open(&files).unwrap();
        assert_eq!(list(&database, 0, u64::MAX), [application()], "{step}");
    }

    // The same database can try again.
    let database = open(&files).unwrap();
    add(&database, &patch_meta(1), 0xA1);
    files.fail_after(1, fs::NOT_ENOUGH_FREE_SPACE_SD_CARD);
    assert!(database.commit().is_err());
    files.stop_failures();
    database.commit().unwrap();
    files.restart();
    assert_eq!(open(&files).unwrap().count(), Ok(2));
}

/// Calls everything that reads the content metas.
fn read_everything(database: &dyn ContentMetaDatabase) {
    let mut keys = [ContentMetaKey::default(); 8];
    let _ = database.list(
        &mut keys,
        ContentMetaType::UNKNOWN,
        APPLICATION,
        0,
        u64::MAX,
        ContentInstallType::UNKNOWN,
    );
    let _ = database.list_application(
        &mut [ApplicationContentMetaKey::default(); 8],
        ContentMetaType::UNKNOWN,
    );
    let _ = database.lookup_orphan_content(&mut [false; 2], &[ContentId::INVALID; 2]);
    let _ = database.has_attributes(ContentMetaAttributes::all());
    for key in list(database, 0, u64::MAX) {
        let _ = database.content_info_by_type(key, ContentType::PROGRAM);
        let _ = database.content_info_by_type_and_id_offset(key, ContentType::META, 0);
        let _ = database.list_content_info(&mut [ContentInfo::default(); 8], key, 0);
        let _ = database.list_content_meta_info(&mut [ContentMetaInfo::default(); 8], key, 0);
        let _ = database.required_system_version(key);
        let _ = database.patch_content_meta_id(key);
        let _ = database.owner_application_id(key);
        let _ = database.content_accessibilities(key);
        let _ = database.has_content(key, ContentId::INVALID);
    }
}

#[test]
fn damaged_files_do_not_panic() {
    let files = save_data();
    let database = open(&files).unwrap();
    add_everything(&database);
    database.commit().unwrap();
    let file = files.read(FILE).unwrap();

    let heap = meta_heap(0x4_0000);
    let free = heap.state().total_free_size;
    for offset in 0..file.len() {
        let mut damaged = file.clone();
        damaged[offset] ^= 0xFF;
        files.write(FILE, &damaged);
        if let Ok(database) = open_in(&files, heap) {
            read_everything(&database);
        }
    }
    for size in 0..file.len() {
        files.write(FILE, &file[..size]);
        let error = open_in(&files, heap).unwrap_err();
        let expected = [kvdb::INVALID_KEY_VALUE, kvdb::ALLOCATION_FAILED];
        assert!(expected.contains(&error), "{size:#x}");
    }
    assert_eq!(heap.state().total_free_size, free, "nothing leaks");
}

#[test]
fn damaged_entries_are_an_error() {
    let database = open(&save_data()).unwrap();
    add_everything(&database);
    database.set(patch(1), &[0xFF; 9]).unwrap();
    let damaged = ncm::INVALID_CONTENT_META_FILE_SIZE;
    assert_eq!(database.required_system_version(patch(1)), Err(damaged));
    assert_eq!(database.required_system_version(patch(2)), Ok(21));
    // Otherwise the contents of the entry would look like orphans, and get deleted.
    assert_eq!(
        database.lookup_orphan_content(&mut [false], &[content_id(3)]),
        Err(damaged)
    );
}

#[test]
fn databases_have_a_limit() {
    let files = save_data();
    let heap = meta_heap(0x8000);
    let database = open_in(&files, heap).unwrap();
    let full = heap.state();
    assert!(full.peak_total_allocated_size > 0);
    assert_eq!(
        database.set(application(), &[0; 0x8000]),
        Err(kvdb::ALLOCATION_FAILED)
    );
    for version in 0..0x20 {
        database.set(patch(version), &[1; 0x10]).unwrap();
    }
    assert_eq!(
        database.set(patch(0x20), &[1; 0x10]),
        Err(kvdb::OUT_OF_KEY_RESOURCE)
    );
    assert!(heap.state().peak_total_allocated_size > full.peak_total_allocated_size);
    assert_eq!(heap.state().peak_allocated_size, 0x8000);

    // Another database can use the memory of a disabled one, even if somebody still has it.
    let free = heap.state().total_free_size;
    database.disable_forcibly().unwrap();
    assert!(heap.state().total_free_size > free);
    assert_eq!(database.count(), Err(ncm::INVALID_CONTENT_META_DATABASE));
    assert_eq!(
        database.has_content(patch(1), content_id(1)),
        Err(ncm::INVALID_CONTENT_META_DATABASE)
    );
    assert_eq!(database.commit(), Err(ncm::INVALID_CONTENT_META_DATABASE));
}

#[test]
fn databases_in_memory_leave_out_the_ends_of_a_range() {
    let database = in_memory();
    add_everything(&database);
    assert_eq!(
        list(&database, APPLICATION.0, ADD_ON_CONTENT),
        [patch(1), patch(2)]
    );
}

#[test]
fn integrated_databases_ask_all_of_them() {
    let (first, second) = (Arc::new(in_memory()), Arc::new(in_memory()));
    add(&*first, &application_meta(), 0xB0);
    add_everything(&*second);

    let database = IntegratedContentMetaDatabase::new();
    let key = application();
    assert_eq!(database.has(key), Ok(false));
    assert_eq!(database.count(), Ok(0));
    assert_eq!(database.size(key), Err(ncm::CONTENT_META_NOT_FOUND));
    database.add(2, second);
    database.add(1, first);

    assert_eq!(
        database.content_id_by_type(key, ContentType::META),
        Ok(content_id(0xB0))
    );
    assert_eq!(
        database.content_id_by_type(patch(1), ContentType::META),
        Ok(content_id(0xA1))
    );
    assert_eq!(database.count(), Ok(6));
    assert_eq!(database.has(patch(1)), Ok(true));
    assert_eq!(database.has(patch(9)), Err(ncm::CONTENT_META_NOT_FOUND));
    assert_eq!(database.has_all(&[key, patch(1)]), Ok(true));
    let keys = list(&database, 0, u64::MAX);
    assert_eq!(keys.len(), 6);
    assert_eq!(keys[0], key);
    let mut infos = [ContentInfo::default(); 4];
    assert_eq!(database.list_content_info(&mut infos, patch(1), 0), Ok(2));
    assert_eq!(
        database.list_content_info(&mut infos, patch(9), 0),
        Err(ncm::CONTENT_META_NOT_FOUND)
    );
    assert_eq!(database.has_content(patch(1), content_id(3)), Ok(true));
    assert_eq!(
        database.has_attributes(ContentMetaAttributes::all()),
        Ok(ContentMetaAttributes::REBOOTLESS)
    );

    assert_eq!(database.set(key, &[]), Err(ncm::INVALID_OPERATION));
    assert_eq!(database.remove(key), Err(ncm::INVALID_OPERATION));
    assert_eq!(database.commit(), Err(ncm::INVALID_OPERATION));
    database.disable_forcibly().unwrap();
    assert_eq!(database.has(key), Err(ncm::INVALID_CONTENT_META_DATABASE));
}
