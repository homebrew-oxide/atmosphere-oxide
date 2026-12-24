// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

mod common;

use std::sync::Arc;

use ams_fs::ContentAttributes;
use ams_kvdb::MemoryKeyValueStore;
use ams_ncm::database::LocalContentMetaDatabase;
use ams_ncm::meta::*;
use ams_ncm::storage::*;
use ams_ncm::*;
use ams_ncm_types::{ApplicationId, ContentMetaKey, ContentType, SystemUpdateId};
use ams_os::set_target_firmware;
use ams_results::{fs, ncm};
use ams_sf::TargetFirmware;
use bytemuck::{Zeroable, bytes_of};
use common::files::MemoryFileSystem;
use common::platform::TestPlatform;
use common::{PackagedMeta, content_id, meta_heap, packaged_content};

const NONE: ContentAttributes = ContentAttributes::empty();

fn database() -> LocalContentMetaDatabase {
    let store = MemoryKeyValueStore::new_in(16, meta_heap(0x10_0000)).unwrap();
    LocalContentMetaDatabase::in_memory(store)
}

fn application(id: u64, version: u32) -> PackagedMeta {
    let header = ApplicationMetaExtendedHeader::zeroed();
    let mut meta = PackagedMeta::new(
        ContentMetaKey::application(ApplicationId(id), version),
        &header,
    );
    meta.contents = vec![packaged_content(9, 0x40, ContentType::PROGRAM)];
    meta
}

impl TestPlatform {
    fn add_meta(&self, path: &str, meta: &[u8]) {
        let files = MemoryFileSystem::new();
        files.write("/readme.txt", b"no content meta");
        files.write("/Application_0100000000001000.cnmt", meta);
        let mut metas = self.metas.lock().unwrap();
        metas.insert(path.to_string(), Arc::new(files));
    }
}

const PATH: &str = "@User:/meta.nca";

#[test]
fn content_metas_are_read_from_files() {
    let platform = TestPlatform::default();
    let path = Path::from_static(PATH);
    let data = application(0x1000, 5).build();
    platform.add_meta(PATH, &data);

    let read = |part| read_content_meta(&platform, &path, NONE, part);
    assert_eq!(read(MetaPart::All).unwrap(), data);
    // There is no extended data, so that only the digest is missing.
    let part = read(MetaPart::WithoutExtendedData).unwrap();
    assert_eq!(part, data[..data.len() - 0x20]);

    platform.add_meta(PATH, &data[..0x1f]);
    let error = Err(ncm::INVALID_CONTENT_META_FILE_SIZE);
    assert_eq!(read(MetaPart::WithoutExtendedData), error);
    platform.add_meta(PATH, &data[..0x40]);
    assert_eq!(read(MetaPart::WithoutExtendedData), Err(fs::OUT_OF_RANGE));

    let empty: Arc<dyn ams_fs::FileSystem> = Arc::new(MemoryFileSystem::new());
    platform
        .metas
        .lock()
        .unwrap()
        .insert(PATH.to_string(), empty);
    assert_eq!(read(MetaPart::All), Err(ncm::CONTENT_META_NOT_FOUND));
}

#[test]
fn attributes_are_tried_after_a_wrong_signature_only() {
    let path = Path::from_static(PATH);
    let try_read = |error| {
        let platform = TestPlatform {
            meta_error: Some(error),
            ..Default::default()
        };
        platform.add_meta("other", &[]);
        try_read_content_meta(&platform, &path, MetaPart::All)
    };
    assert_eq!(try_read(fs::TARGET_NOT_FOUND), Err(fs::TARGET_NOT_FOUND));

    let platform = TestPlatform {
        all_attributes_only: true,
        ..Default::default()
    };
    let data = application(0x1000, 5).build();
    platform.add_meta(PATH, &data);
    let result = try_read_content_meta(&platform, &path, MetaPart::All);
    assert_eq!(result, Ok((data, ContentAttributes::ALL)));
}

#[test]
fn system_updates_have_content_metas_for_each_variation() {
    let info = |id: u64| bytemuck::cast::<[u64; 2], ContentMetaInfo>([id, 0]);
    let variation = |id: u32, refers_to_base: bool| {
        FirmwareVariationInfo::new(refers_to_base, if refers_to_base { 0 } else { id })
    };
    let build = |variations: &[(u32, bool)]| {
        let header = SystemUpdateMetaExtendedHeader {
            extended_data_size: 1,
        };
        let key = ContentMetaKey::system_update(SystemUpdateId(0x100_0000_0000_0816), 1);
        let mut meta = PackagedMeta::new(key, &header);
        meta.content_metas = vec![info(1), info(2)];
        meta.extended_data = bytes_of(&[2, variations.len() as u32]).to_vec();
        for (id, _) in variations {
            meta.extended_data.extend(id.to_le_bytes());
        }
        for (id, refers_to_base) in variations {
            let variation = variation(*id, *refers_to_base);
            meta.extended_data.extend(bytes_of(&variation));
        }
        for (id, refers_to_base) in variations {
            for number in 0..if *refers_to_base { 0 } else { *id } {
                let info = info(u64::from(id * 0x10 + number));
                meta.extended_data.extend(bytes_of(&info));
            }
        }
        meta.extended_header = (meta.extended_data.len() as u32).to_le_bytes().to_vec();
        meta.build()
    };
    let list = |variations: &[(u32, bool)], id| {
        let platform = TestPlatform::default();
        platform.add_meta(PATH, &build(variations));
        let path = Path::from_static(PATH);
        let infos = read_variation_content_metas(&platform, &path, NONE, FirmwareVariationId(id))?;
        Ok(infos.iter().map(|info| info.id).collect::<Vec<_>>())
    };

    let mixed = [(1, true), (2, false), (3, false)];
    assert_eq!(list(&mixed, 1), Ok(vec![1, 2]));
    assert_eq!(list(&mixed, 2), Ok(vec![0x20, 0x21]));
    assert_eq!(list(&mixed, 3), Ok(vec![0x30, 0x31, 0x32]));
    assert_eq!(list(&mixed, 4), Err(ncm::INVALID_FIRMWARE_VARIATION));
    assert_eq!(list(&[(1, true)], 4), Ok(vec![1, 2]));
}

#[test]
fn databases_are_built_from_a_package() {
    let platform = TestPlatform::default();
    let files = MemoryFileSystem::new();
    let name = |number| format!("{}.cnmt.nca", content_id(number));
    for (number, id) in [(1, 0x1000), (2, 0x2000)] {
        files.write(&format!("/update/{}", name(number)), &[0; 0x99]);
        let path = format!("@Sdcard:/update/{}", name(number));
        platform.add_meta(&path, &application(id, 3).build());
    }
    files.write("/update/03030303030303030303030303030303.nca", &[]);
    let package = ContentRoot::new(
        Arc::new(files.clone()),
        ams_fs::Path::from_static("/update"),
        Path::from_static("@Sdcard:/update"),
    )
    .unwrap();

    let database = database();
    let builder = ContentMetaDatabaseBuilder::new(&database, &platform);
    builder.build_from_package(&package).unwrap();
    let key = ContentMetaKey::application(ApplicationId(0x2000), 3);
    let meta = database.content_info_by_type(key, ContentType::META);
    assert_eq!(meta.unwrap().content_id, content_id(2));
    assert_eq!(meta.unwrap().size(), 0x99);
    let program = database.content_id_by_type(key, ContentType::PROGRAM);
    assert_eq!(program, Ok(content_id(9)));
    assert_eq!(database.count(), Ok(2));

    let mut ids = [ApplicationId::INVALID; 2];
    let list = |ids: &mut [_]| list_application_package(&platform, &package, ids);
    assert_eq!(list(&mut ids), Ok(2));
    assert_eq!(ids, [ApplicationId(0x1000), ApplicationId(0x2000)]);
    assert_eq!(list(&mut ids[..1]), Err(ncm::BUFFER_INSUFFICIENT));

    builder.cleanup().unwrap();
    assert_eq!(database.count(), Ok(0));

    files.write("/update/meta.cnmt.nca", &[]);
    platform.add_meta(
        "@Sdcard:/update/meta.cnmt.nca",
        &application(0x3000, 3).build(),
    );
    let result = builder.build_from_package(&package);
    assert_eq!(result, Err(ncm::INVALID_PACKAGE_FORMAT));
}

#[test]
fn databases_are_built_from_a_storage() {
    set_target_firmware(TargetFirmware::V9_0_0);
    let platform = Arc::new(TestPlatform::default());
    let files = MemoryFileSystem::new();
    let root = ContentRoot::new(
        Arc::new(files.clone()),
        ams_fs::Path::ROOT,
        Path::from_static("@System:/"),
    )
    .unwrap();
    WritableContentStorage::create(&root).unwrap();
    // More than the builder asks for at once.
    for number in 0..0x50 {
        let name = format!("registered/{}.nca", content_id(number));
        files.write(&format!("/{name}"), &[0; 0x20]);
        if number % 2 == 0 {
            let meta = application(0x1000 + u64::from(number), 1).build();
            let meta = if number == 2 { &meta[..0x10] } else { &meta };
            platform.add_meta(&format!("@System://{name}"), meta);
        }
    }
    let storage = WritableContentStorage::open(
        root,
        platform.clone(),
        ContentLayout::Flat,
        PlaceHolderLayout::Flat,
        false,
        Arc::new(RightsIdCache::new()),
    )
    .unwrap();

    let store = MemoryKeyValueStore::new_in(0x100, meta_heap(0x10_0000)).unwrap();
    let database = LocalContentMetaDatabase::in_memory(store);
    ContentMetaDatabaseBuilder::new(&database, &*platform)
        .build_from_storage(&storage)
        .unwrap();
    // The one that is cut off is left out.
    assert_eq!(database.count(), Ok(0x27));
}
