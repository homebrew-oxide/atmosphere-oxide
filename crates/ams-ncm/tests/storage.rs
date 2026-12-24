// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use std::sync::Arc;

use ams_fs::ContentAttributes;
use ams_ncm::storage::*;
use ams_ncm::{ContentRoot, ContentStorage, Path, RightsId, RightsIdCache};
use ams_ncm_mock::files::MemoryFileSystem;
use ams_ncm_mock::platform::{TestPlatform, rights_id_of, text};
use ams_ncm_mock::{content_id, place_holder_id};
use ams_ncm_types::{ContentId, PlaceHolderId, ProgramId};
use ams_os::set_target_firmware;
use ams_results::{Result, fs, ncm};
use ams_sf::TargetFirmware;

const NONE: ContentAttributes = ContentAttributes::empty();

const A: &str = "0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a";
const B: &str = "0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b";

struct Fixture {
    files: MemoryFileSystem,
    platform: Arc<TestPlatform>,
    root: ContentRoot,
}

impl Fixture {
    fn new() -> Self {
        set_target_firmware(TargetFirmware::V9_0_0);
        let files = MemoryFileSystem::new();
        let root = ContentRoot::new(
            Arc::new(files.clone()),
            ams_fs::Path::ROOT,
            Path::from_static("@User:/"),
        );
        Self {
            files,
            platform: Arc::default(),
            root: root.unwrap(),
        }
    }

    fn open(
        &self,
        layout: ContentLayout,
        place_holder_layout: PlaceHolderLayout,
    ) -> Result<WritableContentStorage> {
        WritableContentStorage::open(
            self.root.clone(),
            self.platform.clone(),
            layout,
            place_holder_layout,
            false,
            Arc::new(RightsIdCache::new()),
        )
    }

    fn flat(&self) -> WritableContentStorage {
        WritableContentStorage::create(&self.root).unwrap();
        self.open(ContentLayout::Flat, PlaceHolderLayout::Flat)
            .unwrap()
    }

    fn deep(&self) -> WritableContentStorage {
        WritableContentStorage::create(&self.root).unwrap();
        self.open(
            ContentLayout::Fat4kCluster,
            PlaceHolderLayout::Fat16kCluster,
        )
        .unwrap()
    }
}

/// Installs a content with these data.
fn install(storage: &WritableContentStorage, number: u8, data: &[u8]) {
    let (place_holder, content) = (place_holder_id(number), content_id(number));
    storage
        .create_place_holder(place_holder, content, data.len() as i64)
        .unwrap();
    storage.write_place_holder(place_holder, 0, data).unwrap();
    storage.register(place_holder, content).unwrap();
}

#[test]
fn layouts_use_the_hash_of_the_id() {
    let id = content_id(0x0A);
    let hash = ams_crypto::sha256(&id.0);
    let hash = u32::from(hash[0]) | u32::from(hash[1]) << 8;
    let path = |layout: ContentLayout| {
        let path = layout.path("/registered", id).unwrap();
        String::from_utf8(path.as_path().as_bytes().to_vec()).unwrap()
    };

    assert_eq!(path(ContentLayout::Flat), format!("/registered/{A}.nca"));
    assert_eq!(
        path(ContentLayout::Fat4kCluster),
        format!(
            "/registered/{:08X}/{:08X}/{A}.nca",
            hash >> 10,
            hash >> 4 & 0x3F
        )
    );
    assert_eq!(
        path(ContentLayout::Fat16kCluster),
        format!("/registered/{:08X}/{A}.nca", hash & 0xFF)
    );
    assert_eq!(
        path(ContentLayout::Fat32kCluster),
        format!("/registered/{:08X}/{A}.nca", hash >> 6)
    );
    let path = PlaceHolderLayout::Fat16kCluster
        .path("/placehld", place_holder_id(0x0A))
        .unwrap();
    assert_eq!(
        path.as_path().as_bytes(),
        format!("/placehld/{:08X}/{A}.nca", hash & 0xFF).as_bytes()
    );
}

#[test]
fn storages_need_both_directories() {
    let fixture = Fixture::new();
    let open = || {
        fixture
            .open(ContentLayout::Flat, PlaceHolderLayout::Flat)
            .map(|_| ())
    };
    assert_eq!(open(), Err(ncm::CONTENT_STORAGE_BASE_NOT_FOUND));
    fixture.files.create_directories("/registered");
    assert_eq!(open(), Err(ncm::INVALID_CONTENT_STORAGE_BASE));
    WritableContentStorage::create(&fixture.root).unwrap();
    assert_eq!(open(), Ok(()));

    install(&fixture.flat(), 1, b"content");
    WritableContentStorage::cleanup(&fixture.root).unwrap();
    assert!(fixture.files.files().is_empty());
    assert_eq!(open(), Ok(()));
}

#[test]
fn contents_are_installed_from_placeholders() {
    let fixture = Fixture::new();
    let storage = fixture.flat();
    let (place_holder, content) = (place_holder_id(0x0A), content_id(0x0B));

    storage
        .create_place_holder(place_holder, content, 8)
        .unwrap();
    assert_eq!(storage.has_place_holder(place_holder), Ok(true));
    assert_eq!(storage.has(content), Ok(false));
    assert_eq!(
        storage.create_place_holder(place_holder, content, 8),
        Err(ncm::PLACE_HOLDER_ALREADY_EXISTS)
    );
    storage
        .write_place_holder(place_holder, 0, b"some")
        .unwrap();
    storage
        .write_place_holder(place_holder, 4, b"data")
        .unwrap();
    assert_eq!(storage.size_from_place_holder_id(place_holder), Ok(8));
    assert_eq!(
        storage.write_place_holder(place_holder, 6, b"data"),
        Err(fs::FILE_EXTENSION_WITHOUT_OPEN_MODE_ALLOW_APPEND)
    );
    assert_eq!(
        storage.write_place_holder(place_holder, -1, b"data"),
        Err(ncm::INVALID_OFFSET)
    );

    storage.register(place_holder, content).unwrap();
    assert_eq!(
        fixture.files.files(),
        [format!("/registered/{B}.nca")],
        "the placeholder is gone"
    );
    assert_eq!(storage.has(content), Ok(true));
    assert_eq!(storage.size_from_content_id(content), Ok(8));
    let mut data = [0; 6];
    storage.read_content_id_file(&mut data, content, 2).unwrap();
    assert_eq!(&data, b"medata");
    assert_eq!(
        storage.read_content_id_file(&mut data, content, 3),
        Err(fs::OUT_OF_RANGE)
    );
    assert_eq!(
        text(&storage.path(content).unwrap()),
        format!("@User://registered/{B}.nca")
    );
    assert_eq!(
        text(&storage.place_holder_path(place_holder).unwrap()),
        format!("@User://placehld/{A}.nca")
    );

    assert_eq!(
        storage.register(place_holder, content),
        Err(ncm::PLACE_HOLDER_NOT_FOUND)
    );
    storage
        .create_place_holder(place_holder, content, 1)
        .unwrap();
    assert_eq!(
        storage.register(place_holder, content),
        Err(ncm::CONTENT_ALREADY_EXISTS)
    );
    storage.delete(content).unwrap();
    assert_eq!(storage.delete(content), Err(ncm::CONTENT_NOT_FOUND));
    assert_eq!(
        storage.read_content_id_file(&mut data, content, 0),
        Err(ncm::CONTENT_NOT_FOUND)
    );
}

#[test]
fn writes_of_unknown_placeholders_fail() {
    let storage = Fixture::new().flat();
    let id = place_holder_id(1);
    assert_eq!(
        storage.write_place_holder(id, 0, b"x"),
        Err(ncm::PLACE_HOLDER_NOT_FOUND)
    );
    assert_eq!(
        storage.set_place_holder_size(id, 1),
        Err(ncm::PLACE_HOLDER_NOT_FOUND)
    );
    assert_eq!(
        storage.delete_place_holder(id),
        Err(ncm::PLACE_HOLDER_NOT_FOUND)
    );
    assert_eq!(
        storage.size_from_place_holder_id(id),
        Err(fs::PATH_NOT_FOUND)
    );
}

#[test]
fn many_placeholders_are_written_in_turns() {
    let fixture = Fixture::new();
    let storage = fixture.deep();
    for number in 0..5 {
        storage
            .create_place_holder(place_holder_id(number), content_id(number), 4)
            .unwrap();
    }
    for offset in 0..4 {
        for number in 0..5 {
            storage
                .write_place_holder(place_holder_id(number), offset, &[number + offset as u8])
                .unwrap();
        }
    }
    storage
        .set_place_holder_size(place_holder_id(4), 2)
        .unwrap();
    storage.delete_place_holder(place_holder_id(0)).unwrap();
    storage.flush_place_holder().unwrap();
    assert!(fixture.files.flushes() > 0);

    let mut ids = [PlaceHolderId::INVALID; 4];
    assert_eq!(storage.list_place_holder(&mut ids), Ok(4));
    ids.sort();
    assert_eq!(ids, [1, 2, 3, 4].map(place_holder_id));
    assert_eq!(
        storage.list_place_holder(&mut ids[..3]),
        Err(ncm::BUFFER_INSUFFICIENT)
    );
    for number in 1..5 {
        let path = text(&storage.place_holder_path(place_holder_id(number)).unwrap());
        let data = fixture.files.read(&path["@User:/".len()..]).unwrap();
        let expected = [number, number + 1, number + 2, number + 3];
        assert_eq!(data, expected[..if number == 4 { 2 } else { 4 }]);
    }

    storage.cleanup_all_place_holder().unwrap();
    assert_eq!(storage.list_place_holder(&mut ids), Ok(0));
}

#[test]
fn strange_files_between_placeholders_are_an_error() {
    let fixture = Fixture::new();
    let storage = fixture.flat();
    let mut ids = [PlaceHolderId::INVALID; 4];
    for name in [
        format!("{A}.nca2"),
        format!("{A}.txt"),
        A.to_string(),
        format!("{}.nca", &A[1..]),
        format!("g{}.nca", &A[1..]),
    ] {
        let path = format!("/placehld/{name}");
        fixture.files.write(&path, b"");
        assert_eq!(
            storage.list_place_holder(&mut ids),
            Err(ncm::INVALID_PLACE_HOLDER_FILE),
            "{name}"
        );
        assert_eq!(
            storage.list_place_holder(&mut []),
            Err(ncm::INVALID_PLACE_HOLDER_FILE),
            "{name}"
        );
        storage.cleanup_all_place_holder().unwrap();
    }
}

#[test]
fn contents_are_listed_in_pieces() {
    let fixture = Fixture::new();
    let storage = fixture.deep();
    for number in 0..40 {
        install(&storage, number, &[number]);
    }
    // Other files count, but are not in the list.
    fixture.files.write("/registered/readme.txt", b"");
    assert_eq!(storage.content_count(), Ok(41));

    let mut all = Vec::new();
    let mut ids = [ContentId::INVALID; 7];
    loop {
        let count = storage.list_content_id(&mut ids, all.len() as i32).unwrap();
        all.extend_from_slice(&ids[..count]);
        if count == 0 {
            break;
        }
    }
    assert_eq!(all.len(), 40);

    // An offset that does not continue starts from the beginning.
    assert_eq!(storage.list_content_id(&mut ids, 3), Ok(7));
    assert_eq!(ids, all[3..10]);
    assert_eq!(storage.list_content_id(&mut ids, 38), Ok(2));
    assert_eq!(ids[..2], all[38..]);
    assert_eq!(storage.list_content_id(&mut ids, 41), Ok(0));
    assert_eq!(storage.list_content_id(&mut ids, 0), Ok(7));
    assert_eq!(ids, all[..7]);
    assert_eq!(
        storage.list_content_id(&mut ids, -1),
        Err(ncm::INVALID_OFFSET)
    );

    all.sort();
    let expected: Vec<_> = (0..40).map(content_id).collect();
    assert_eq!(all, expected);
}

#[test]
fn contents_turn_back_into_placeholders() {
    let fixture = Fixture::new();
    let storage = fixture.deep();
    install(&storage, 1, b"old");
    let mut data = [0; 3];
    storage
        .read_content_id_file(&mut data, content_id(1), 0)
        .unwrap();

    storage
        .revert_to_place_holder(place_holder_id(9), content_id(1), content_id(2))
        .unwrap();
    assert_eq!(storage.has(content_id(1)), Ok(false));
    storage
        .write_place_holder(place_holder_id(9), 0, b"new")
        .unwrap();
    storage.register(place_holder_id(9), content_id(2)).unwrap();
    storage
        .read_content_id_file(&mut data, content_id(2), 0)
        .unwrap();
    assert_eq!(&data, b"new");
    assert_eq!(
        storage.revert_to_place_holder(place_holder_id(9), content_id(1), content_id(3)),
        Err(ncm::PLACE_HOLDER_NOT_FOUND)
    );
}

#[test]
fn failed_changes_leave_the_placeholder() {
    let fixture = Fixture::new();
    let storage = fixture.flat();
    let (place_holder, content) = (place_holder_id(1), content_id(1));
    storage
        .create_place_holder(place_holder, content, 4)
        .unwrap();
    storage.write_place_holder(place_holder, 0, b"da").unwrap();

    fixture
        .files
        .fail_after(0, fs::NOT_ENOUGH_FREE_SPACE_SD_CARD);
    assert_eq!(
        storage.write_place_holder(place_holder, 2, b"ta"),
        Err(fs::NOT_ENOUGH_FREE_SPACE_SD_CARD)
    );
    assert_eq!(
        storage.register(place_holder, content),
        Err(fs::NOT_ENOUGH_FREE_SPACE_SD_CARD)
    );
    assert_eq!(storage.has(content), Ok(false));

    fixture.files.stop_failures();
    storage.write_place_holder(place_holder, 2, b"ta").unwrap();
    storage.register(place_holder, content).unwrap();
    let mut data = [0; 4];
    storage.read_content_id_file(&mut data, content, 0).unwrap();
    assert_eq!(&data, b"data");
}

#[test]
fn failed_writes_fail_until_the_file_is_open_again() {
    let fixture = Fixture::new();
    let storage = fixture.flat();
    let id = place_holder_id(1);
    storage.create_place_holder(id, content_id(1), 4).unwrap();
    storage.write_place_holder(id, 0, b"da").unwrap();

    let error = fs::TARGET_LOCKED;
    fixture.files.fail_after(0, error);
    assert_eq!(storage.write_place_holder(id, 2, b"ta"), Err(error));
    fixture.files.stop_failures();
    assert_eq!(storage.write_place_holder(id, 2, b"ta"), Err(error));
    assert_eq!(storage.size_from_place_holder_id(id), Err(error));

    storage.flush_place_holder().unwrap();
    storage.write_place_holder(id, 2, b"ta").unwrap();
    assert_eq!(storage.size_from_place_holder_id(id), Ok(4));
}

#[test]
fn directories_become_files_again() {
    let fixture = Fixture::new();
    let storage = fixture.flat();
    let (content, place_holder) = (format!("/registered/{A}.nca"), format!("/placehld/{B}.nca"));
    fixture.files.write(&format!("{content}/00"), b"first ");
    fixture.files.write(&format!("{content}/01"), b"second");
    fixture.files.write(&format!("{place_holder}/00"), b"third");
    fixture.files.write("/registered/other/00", b"other");
    assert_eq!(storage.has(content_id(0x0A)), Ok(false));

    storage.repair_invalid_file_attribute().unwrap();
    assert_eq!(fixture.files.read(&content).unwrap(), b"first second");
    assert_eq!(fixture.files.read(&place_holder).unwrap(), b"third");
    assert_eq!(storage.has(content_id(0x0A)), Ok(true));
    assert!(fixture.files.read("/registered/other/00").is_some());
}

#[test]
fn tickets_are_remembered() {
    let fixture = Fixture::new();
    let storage = fixture.flat();
    let path = format!("@User://registered/{A}.nca");
    let id = content_id(0x0A);
    for _ in 0..2 {
        assert_eq!(
            storage.rights_id_from_content_id(id, NONE),
            Ok(rights_id_of(&path))
        );
    }
    let requests = || fixture.platform.rights_id_requests.lock().unwrap().len();
    assert_eq!(requests(), 1);

    let place_holder = place_holder_id(1);
    for _ in 0..2 {
        storage
            .rights_id_from_place_holder_id_with_cache(place_holder, content_id(2), NONE)
            .unwrap();
    }
    assert_eq!(requests(), 2);
    storage
        .rights_id_from_content_id(content_id(2), NONE)
        .unwrap();
    assert_eq!(requests(), 2);
    for _ in 0..2 {
        storage
            .rights_id_from_place_holder_id(place_holder, NONE)
            .unwrap();
    }
    assert_eq!(requests(), 4);
    assert_eq!(
        storage.program_id(id, NONE),
        Ok(ProgramId(path.len() as u64))
    );
}

#[test]
fn full_ticket_caches_replace_the_oldest_entry() {
    let cache = RightsIdCache::new();
    let rights_id = |number| RightsId::new(ams_fs::RightsId([number; 16]), 0);
    for number in 0..0x80 {
        cache.store(content_id(number), rights_id(number));
    }
    assert_eq!(cache.find(content_id(0)), Some(rights_id(0)));
    cache.store(content_id(2), rights_id(0xFF));
    cache.store(content_id(0x80), rights_id(0x80));
    assert_eq!(cache.find(content_id(1)), None);
    assert_eq!(cache.find(content_id(0)), Some(rights_id(0)));
    assert_eq!(cache.find(content_id(2)), Some(rights_id(0xFF)));
    assert_eq!(cache.find(content_id(0x80)), Some(rights_id(0x80)));
    cache.invalidate();
    assert_eq!(cache.find(content_id(0)), None);
}

#[test]
fn disabled_storages_refuse_requests() {
    let fixture = Fixture::new();
    let storage = fixture.flat();
    install(&storage, 1, b"content");
    storage.disable_forcibly().unwrap();

    let id = content_id(1);
    assert_eq!(storage.has(id), Err(ncm::INVALID_CONTENT_STORAGE));
    assert_eq!(storage.path(id), Err(ncm::INVALID_CONTENT_STORAGE));
    assert_eq!(
        storage.generate_place_holder_id(),
        Err(ncm::INVALID_CONTENT_STORAGE)
    );
    assert_eq!(
        storage.write_place_holder(place_holder_id(1), -1, &[]),
        Err(ncm::INVALID_OFFSET)
    );
    assert_eq!(
        storage.register_path(id, &Path::EMPTY),
        Err(ncm::INVALID_OPERATION)
    );
    assert_eq!(storage.total_space_size(), Ok(1 << 32));
}

#[test]
fn game_cards_have_content_metas_with_another_name() {
    let fixture = Fixture::new();
    fixture.files.write(&format!("/{A}.nca"), b"program");
    fixture.files.write(&format!("/{B}.cnmt.nca"), b"meta");
    let storage = ReadOnlyContentStorage::new(
        fixture.root.clone(),
        fixture.platform.clone(),
        ContentLayout::Flat,
    );

    let (program, meta) = (content_id(0x0A), content_id(0x0B));
    assert_eq!(storage.has(program), Ok(true));
    assert_eq!(storage.has(meta), Ok(true));
    assert_eq!(storage.has(content_id(1)), Ok(false));
    assert_eq!(
        text(&storage.path(program).unwrap()),
        format!("@User://{A}.nca")
    );
    assert_eq!(
        text(&storage.path(meta).unwrap()),
        format!("@User://{B}.cnmt.nca")
    );
    assert_eq!(storage.size_from_content_id(program), Ok(7));
    let mut data = [0; 3];
    storage.read_content_id_file(&mut data, meta, 1).unwrap();
    assert_eq!(&data, b"eta");
    assert_eq!(
        storage.read_content_id_file(&mut data, content_id(1), 0),
        Err(fs::PATH_NOT_FOUND)
    );
    assert_eq!(storage.delete(program), Err(ncm::NOT_SUPPORTED));
    assert_eq!(storage.clear_registered_path(), Err(ncm::INVALID_OPERATION));
    storage.disable_forcibly().unwrap();
    assert_eq!(storage.has(meta), Err(ncm::INVALID_CONTENT_STORAGE));
}

#[test]
fn computers_have_contents_with_any_path() {
    let platform = Arc::new(TestPlatform::default());
    let contents = Arc::new(RegisteredHostContent::new());
    let storage = HostContentStorage::new(contents.clone(), platform);
    let id = content_id(1);

    assert_eq!(storage.has(id), Ok(false));
    assert_eq!(storage.path(id), Err(ncm::CONTENT_NOT_FOUND));
    let register = |path: &'static str| storage.register_path(id, &Path::from_static(path));
    register("@Host:/a.nca").unwrap();
    assert_eq!(storage.has(id), Ok(true));
    assert_eq!(
        storage.program_id(id, NONE),
        Err(ncm::INVALID_CONTENT_META_DIRECTORY)
    );
    register("@Host:/b/program.ncd/").unwrap();
    assert_eq!(
        storage.path(id),
        Ok(Path::from_static("@Host:/b/program.ncd/"))
    );
    assert_eq!(storage.program_id(id, NONE), Ok(ProgramId(21)));
    register("@Host:/directory.ncd").unwrap();
    assert_eq!(storage.program_id(id, NONE), Ok(ProgramId(20)));
    assert_eq!(
        storage.rights_id_from_content_id(id, NONE),
        Ok(RightsId::default())
    );
    assert_eq!(
        storage.size_from_content_id(id),
        Err(ncm::INVALID_OPERATION)
    );
    storage.clear_registered_path().unwrap();
    assert_eq!(contents.path(id), Err(ncm::CONTENT_NOT_FOUND));
}

#[test]
fn integrated_storages_ask_all_of_them() {
    let (first, second) = (Fixture::new(), Fixture::new());
    first.files.write(&format!("/{A}.nca"), b"first");
    second.files.write(&format!("/{A}.nca"), b"second");
    second.files.write(&format!("/{B}.nca"), b"second");
    let storage = |fixture: &Fixture| {
        Arc::new(ReadOnlyContentStorage::new(
            fixture.root.clone(),
            fixture.platform.clone(),
            ContentLayout::Flat,
        ))
    };

    let integrated = IntegratedContentStorage::new();
    let (a, b, c) = (content_id(0x0A), content_id(0x0B), content_id(0x0C));
    assert_eq!(integrated.has(a), Ok(false));
    assert_eq!(integrated.path(a), Err(ncm::CONTENT_NOT_FOUND));
    integrated.add(2, storage(&second));
    assert_eq!(integrated.size_from_content_id(a), Ok(6));
    integrated.add(1, storage(&first));
    assert_eq!(integrated.size_from_content_id(a), Ok(5));
    assert_eq!(integrated.size_from_content_id(b), Ok(6));
    assert_eq!(integrated.has(b), Ok(true));
    assert_eq!(integrated.has(c), Err(ncm::CONTENT_NOT_FOUND));
    assert_eq!(integrated.has_place_holder(place_holder_id(1)), Ok(false));
    assert_eq!(integrated.delete(a), Err(ncm::INVALID_OPERATION));
    assert_eq!(integrated.total_space_size(), Ok(0));

    integrated.add(1, storage(&second));
    assert_eq!(integrated.size_from_content_id(a), Ok(6));
    integrated.disable_forcibly().unwrap();
    assert_eq!(integrated.has(a), Err(ncm::INVALID_CONTENT_STORAGE));
}
