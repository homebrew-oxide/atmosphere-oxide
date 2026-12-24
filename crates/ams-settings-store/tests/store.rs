// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};

use ams_fs::{FileSystem, SaveDataFlags, SaveDataId, SaveDataSpaceId};
use ams_fs_mock::MockFileSystem;
use ams_ncm_types::{SystemDataId, SystemProgramId};
use ams_results::{Error, Result, fs, settings};
use ams_settings::{SettingsItemKey, SettingsName};
use ams_settings_store::*;
use ams_smc::HardwareType;
use ams_svc_user::simulation;

const FILE_SIZE: usize = 512 * 1024;
const FLAGS: SaveDataFlags = SaveDataFlags::KEEP_AFTER_REFURBISHMENT
    .union(SaveDataFlags::KEEP_AFTER_RESETTING_SYSTEM_SAVE_DATA);

const GROUP: SettingsName = SettingsName::new("group");

const INFO: SystemSaveDataInfo = SystemSaveDataInfo {
    space_id: SaveDataSpaceId::USER,
    id: 1,
    size: 2,
    journal_size: 3,
    flags: FLAGS,
};

/// A name, a type and a value.
type Entry<'a> = (&'a str, u8, &'a [u8]);

fn file(entries: &[Entry<'_>]) -> Vec<u8> {
    let mut file = vec![0; 4];
    for (name, value_type, value) in entries {
        file.extend((name.len() as u32 + 1).to_le_bytes());
        file.extend(name.as_bytes());
        file.extend([0, *value_type]);
        file.extend((value.len() as u32).to_le_bytes());
        file.extend(*value);
    }
    let size = file.len() as u32;
    file[..4].copy_from_slice(&size.to_le_bytes());
    file
}

/// A console that shares its files with its clones.
#[derive(Clone)]
struct Fake {
    model: HardwareType,
    is_development: bool,
    firmware_debug: MockFileSystem,
    platform_config: MockFileSystem,
    save_data: MockFileSystem,
    /// Nothing if there is no save data.
    flags: Arc<Mutex<Option<SaveDataFlags>>>,
}

impl Fake {
    /// Has the values `one` and `two` from the first file, and `two` and `three` from the second.
    fn new() -> Self {
        let fake = Self {
            model: HardwareType::ICOSA,
            is_development: true,
            firmware_debug: MockFileSystem::new(),
            platform_config: MockFileSystem::new(),
            save_data: MockFileSystem::new(),
            flags: Arc::new(Mutex::new(Some(FLAGS))),
        };
        let all = file(&[("group!one", 1, b"1"), ("group!two", 2, b"22")]);
        fake.firmware_debug.add("/file", all);
        let model = file(&[("group!two", 2, b"two"), ("other!three", 3, b"")]);
        fake.platform_config.add("/file", model);
        fake
    }

    fn store(&self) -> KeyValueStore<Self> {
        KeyValueStore::new(self.clone())
    }

    fn set_changes(&self, entries: &[Entry<'_>]) {
        self.save_data.add("/file", file(entries));
    }
}

impl Console for Fake {
    fn hardware_type(&self) -> HardwareType {
        self.model
    }

    fn is_development(&self) -> bool {
        self.is_development
    }

    fn open_system_data(&self, id: SystemDataId) -> Result<Arc<dyn FileSystem>> {
        let config = match self.model {
            HardwareType::ICOSA => SystemDataId::PLATFORM_CONFIG_ICOSA,
            HardwareType::IOWA => SystemDataId::PLATFORM_CONFIG_ICOSA_MARIKO,
            _ => unreachable!(),
        };
        match id {
            SystemDataId::FIRMWARE_DEBUG_SETTINGS => Ok(Arc::new(self.firmware_debug.clone())),
            id if id == config => Ok(Arc::new(self.platform_config.clone())),
            _ => Err(fs::TARGET_NOT_FOUND),
        }
    }

    fn open_system_save_data(
        &self,
        space_id: SaveDataSpaceId,
        id: SaveDataId,
    ) -> Result<Arc<dyn FileSystem>> {
        if (space_id, id) != (INFO.space_id, INFO.id) {
            assert_eq!(
                (space_id, id),
                (SaveDataSpaceId::SYSTEM, 0x8000_0000_0000_0051)
            );
        }
        match *self.flags.lock().unwrap() {
            Some(FLAGS) => Ok(Arc::new(self.save_data.clone())),
            _ => Err(fs::TARGET_NOT_FOUND),
        }
    }

    fn create_system_save_data(&self, owner: SystemProgramId, info: &SystemSaveDataInfo) -> Result {
        assert_eq!((owner, *info), (SystemProgramId::SETTINGS, INFO));
        *self.flags.lock().unwrap() = Some(info.flags);
        Ok(())
    }

    fn save_data_flags(&self, _: SaveDataSpaceId, _: SaveDataId) -> Result<SaveDataFlags> {
        self.flags.lock().unwrap().ok_or(fs::TARGET_NOT_FOUND)
    }

    fn set_save_data_flags(
        &self,
        _: SaveDataSpaceId,
        _: SaveDataId,
        flags: SaveDataFlags,
    ) -> Result {
        *self.flags.lock().unwrap() = Some(flags);
        Ok(())
    }

    fn disable_auto_save_data_creation(&self) {}
}

fn value(store: &KeyValueStore<Fake>, key: &str) -> Result<Vec<u8>> {
    let mut buffer = [0; 0x100];
    let size = store.value(&GROUP, &SettingsItemKey::new(key), &mut buffer)?;
    Ok(buffer[..size].to_vec())
}

fn set(store: &KeyValueStore<Fake>, key: &str, value: &[u8]) -> Result {
    store.set_value(&GROUP, &SettingsItemKey::new(key), value)
}

#[test]
fn the_file_for_the_model_replaces_defaults() {
    for model in [HardwareType::ICOSA, HardwareType::IOWA] {
        let store = Fake {
            model,
            ..Fake::new()
        }
        .store();
        assert_eq!(value(&store, "one").unwrap(), b"1");
        assert_eq!(value(&store, "two").unwrap(), b"two");
        assert_eq!(
            value(&store, "three"),
            Err(settings::SETTINGS_ITEM_NOT_FOUND)
        );
        assert_eq!(store.item_count(), Ok(3));

        let two = SettingsItemKey::new("two");
        assert_eq!(store.value_size(&GROUP, &two), Ok(3));
        let mut short = [0; 2];
        assert_eq!(store.value(&GROUP, &two, &mut short), Ok(2));
        assert_eq!(short, *b"tw");
    }
}

#[test]
fn changes_only_count_on_consoles_for_development() {
    let changes = [("group!one", 1, &b"new"[..]), ("group!unknown", 1, b"x")];
    let console = Fake::new();
    console.set_changes(&changes);
    let store = console.store();
    assert_eq!(value(&store, "one").unwrap(), b"new");
    assert_eq!(
        value(&store, "unknown"),
        Err(settings::SETTINGS_ITEM_NOT_FOUND)
    );

    let retail = Fake {
        is_development: false,
        ..console
    };
    assert_eq!(value(&retail.store(), "one").unwrap(), b"1");
}

#[test]
fn a_change_goes_to_the_save_data_later() {
    simulation::run(|| {
        let console = Fake::new();
        let store = console.store();
        set(&store, "two", b"x").unwrap();
        set(&store, "one", b"").unwrap();
        assert_eq!(value(&store, "two").unwrap(), b"x");
        assert_eq!(console.save_data.commit_count(), 0);
        store.write_back();
        assert_eq!(console.save_data.commit_count(), 1);

        let mut expected = file(&[("group!one", 1, b""), ("group!two", 2, b"x")]);
        let mut raw = [0; 0x100];
        let size = store.read_save_data(&mut raw).unwrap();
        assert_eq!(raw[..size], expected);
        expected.resize(FILE_SIZE, 0);
        assert!(console.save_data.get("/file").unwrap() == expected);
        assert_eq!(value(&console.store(), "two").unwrap(), b"x");

        // The default does not go into the file, and the same value does not need a write.
        set(&store, "two", b"two").unwrap();
        store
            .reset_value(&GROUP, &SettingsItemKey::new("one"))
            .unwrap();
        store.write_back();
        assert!(
            console
                .save_data
                .get("/file")
                .unwrap()
                .starts_with(&file(&[]))
        );
        set(&store, "two", b"two").unwrap();
        assert_eq!(console.save_data.commit_count(), 2);
    });
}

#[test]
fn a_short_file_grows() {
    simulation::run(|| {
        let console = Fake::new();
        console.set_changes(&[("group!one", 1, b"new")]);
        let store = console.store();
        set(&store, "two", b"x").unwrap();
        set(&store, "two", b"y").unwrap();
        store.write_back();
        let bytes = console.save_data.get("/file").unwrap();
        assert_eq!(bytes.len(), FILE_SIZE);
        assert!(bytes.starts_with(&file(&[("group!one", 1, b"new"), ("group!two", 2, b"y")])));
    });
}

#[test]
fn values_stay_without_a_save_data() {
    let console = Fake::new();
    *console.flags.lock().unwrap() = None;
    let store = console.store();
    assert_eq!(set(&store, "one", b"new"), Err(fs::TARGET_NOT_FOUND));
    assert_eq!(value(&store, "one").unwrap(), b"1");
    assert_eq!(store.read_save_data(&mut [0; 8]), Ok(0));
    // Without the default there is nothing to change.
    assert_eq!(
        set(&store, "none", b""),
        Err(settings::SETTINGS_ITEM_NOT_FOUND)
    );
}

#[test]
fn reset_removes_all_changes() {
    simulation::run(|| {
        let console = Fake::new();
        console.set_changes(&[("group!one", 1, b"new"), ("group!two", 2, b"new")]);
        let store = console.store();
        assert_eq!(value(&store, "one").unwrap(), b"new");
        store.reset().unwrap();
        assert_eq!(value(&store, "one").unwrap(), b"1");
        assert_eq!(value(&store, "two").unwrap(), b"two");
        store.write_back();
        assert_eq!(value(&console.store(), "two").unwrap(), b"two");
    });
}

#[test]
fn goes_through_the_keys_of_a_group() {
    let console = Fake::new();
    let names = [
        "a!1",
        "group!a",
        "group!b",
        "group-2!a",
        "groups!a",
        "z!group!a",
    ];
    let entries = names.map(|name| (name, 0, &b""[..]));
    console.firmware_debug.add("/file", file(&entries));
    console.platform_config.add("/file", file(&[]));
    let store = console.store();

    let mut keys = store.key_iterator(&GROUP).unwrap();
    assert_eq!(keys.key(), b"a");
    store.advance(&mut keys).unwrap();
    assert_eq!(keys.key(), b"b");
    assert_eq!(store.advance(&mut keys), Err(settings::STOP_ITERATION));
    assert_eq!(keys.key(), b"b");
    let missing = store.key_iterator(&SettingsName::new("grou"));
    assert_eq!(missing.err(), Some(settings::SETTINGS_ITEM_NOT_FOUND));

    console.firmware_debug.add("/file", file(&entries[..2]));
    store.reload().unwrap();
    let error = settings::NOT_FOUND_SETTINGS_ITEM_KEY_ITERATOR;
    assert_eq!(store.advance(&mut keys), Err(error));
}

#[test]
fn damaged_defaults_are_an_error() {
    let whole = file(&[("group!one", 1, b"1")]);
    for size in 0..whole.len() {
        let console = Fake::new();
        console.firmware_debug.add("/file", &whole[..size]);
        let store = console.store();
        assert_eq!(value(&store, "one"), Err(fs::OUT_OF_RANGE), "{size} bytes");
        // The next call tries it again.
        console.firmware_debug.add("/file", &whole[..]);
        assert_eq!(value(&store, "one").unwrap(), b"1");
    }

    let load = |changes: &[(usize, u32)]| {
        let mut bytes = whole.clone();
        for &(offset, number) in changes {
            bytes[offset..][..4].copy_from_slice(&number.to_le_bytes());
        }
        let console = Fake::new();
        console.firmware_debug.add("/file", bytes);
        value(&console.store(), "one").err()
    };
    let name = Some(settings::SETTINGS_ITEM_KEY_ALLOCATION_FAILED);
    let value = Some(settings::SETTINGS_ITEM_VALUE_ALLOCATION_FAILED);
    assert_eq!(load(&[]), None);
    assert_eq!(load(&[(0, u32::MAX)]), Some(fs::OUT_OF_RANGE));
    assert_eq!(load(&[(4, u32::MAX)]), name);
    assert_eq!(load(&[(4, 0x1000)]), Some(fs::OUT_OF_RANGE));
    assert_eq!(load(&[(4 + 4 + 10 + 1, u32::MAX)]), value);
    assert_eq!(load(&[(4, 0)]), value);
}

#[test]
fn damaged_changes_do_not_count() {
    let whole = file(&[("group!one", 1, b"new"), ("group!two", 1, b"new")]);
    for size in 0..whole.len() {
        let console = Fake::new();
        console.save_data.add("/file", &whole[..size]);
        let store = console.store();
        assert_eq!(value(&store, "one").unwrap(), b"1", "{size} bytes");
        assert_eq!(value(&store, "two").unwrap(), b"two");
    }

    let console = Fake::new();
    console.save_data.add("/file", vec![0; FILE_SIZE + 1]);
    let store = console.store();
    assert_eq!(value(&store, "one").unwrap(), b"1");
    let error = Err(settings::TOO_LARGE_SYSTEM_SAVE_DATA);
    assert_eq!(set(&store, "one", b"new"), error);
    assert_eq!(value(&store, "one").unwrap(), b"1");
}

#[test]
fn all_values_together_have_a_limit() {
    let console = Fake::new();
    let store = console.store();
    let half = vec![1; FILE_SIZE / 2];
    set(&store, "one", &half).unwrap();
    let error = Err(settings::SETTINGS_ITEM_VALUE_ALLOCATION_FAILED);
    assert_eq!(set(&store, "two", &half), error);
    assert_eq!(value(&store, "two").unwrap(), b"two");
    set(&store, "two", &half[0x1000..]).unwrap();
    store
        .reset_value(&GROUP, &SettingsItemKey::new("one"))
        .unwrap();
    set(&store, "two", b"small").unwrap();
    set(&store, "one", &half).unwrap();
}

#[test]
fn items_for_tests_replace_settings() {
    let console = Fake::new();
    console.firmware_debug.set_failure(Some(fs::TARGET_LOCKED));
    let store = console.store();
    let error: Result<_, Error> = Err(fs::TARGET_LOCKED);
    assert_eq!(value(&store, "one"), error);

    let item = |current_value, default_value| Item {
        name: b"group!one",
        value_type: 7,
        current_value,
        default_value,
    };
    store
        .add_items(&[item(b"a", b"b"), item(b"c", b"d")])
        .unwrap();
    assert_eq!(value(&store, "one").unwrap(), b"c");
    let mut count = 0;
    store
        .for_each_item(|found| {
            count += 1;
            assert_eq!(found, item(b"c", b"d"));
        })
        .unwrap();
    assert_eq!(count, 1);
}

#[test]
fn other_save_data_can_hold_everything() {
    simulation::run(|| {
        let console = Fake::new();
        let store = console.store();
        set(&store, "one", b"new").unwrap();

        let other = Fake::new();
        *other.flags.lock().unwrap() = None;
        let missing = SystemSaveData::open(&other, &INFO, false);
        assert_eq!(missing.err(), Some(fs::TARGET_NOT_FOUND));
        let mut defaults = SystemSaveData::open(&other, &INFO, true).unwrap();
        store.save_all(&mut defaults).unwrap();
        store.write_back();
        let entries = [
            ("group!one", 1, &b"1"[..]),
            ("group!two", 2, b"two"),
            ("other!three", 3, b""),
        ];
        let written = other.save_data.get("/file").unwrap();
        assert!(written.starts_with(&file(&entries)));

        // Flags that are not right change when it opens.
        *console.flags.lock().unwrap() = Some(SaveDataFlags::empty());
        let mut changes = SystemSaveData::open(&console, &INFO, false).unwrap();
        assert_eq!(*console.flags.lock().unwrap(), Some(FLAGS));
        let empty = Fake::new();
        empty.set_changes(&[]);
        let mut empty = SystemSaveData::open(&empty, &INFO, false).unwrap();
        let store = Fake::new().store();
        store
            .reload_from(&mut changes, &mut defaults, &mut empty)
            .unwrap();
        assert_eq!(value(&store, "one").unwrap(), b"new");
        assert_eq!(value(&store, "two").unwrap(), b"two");
    });
}

#[test]
fn a_write_that_fails_later_aborts() {
    simulation::run(|| {
        let console = Fake::new();
        let store = console.store();
        set(&store, "one", b"new").unwrap();
        console.save_data.set_failure(Some(fs::TARGET_LOCKED));
        assert!(catch_unwind(AssertUnwindSafe(|| store.write_back())).is_err());
    });
}

#[test]
fn raw_files_can_be_read() {
    let console = Fake::new();
    let store = console.store();
    let mut buffer = [0; 0x100];
    let size = store.read_firmware_debug(&mut buffer).unwrap();
    assert_eq!(buffer[..size], console.firmware_debug.get("/file").unwrap());
    let size = store.read_platform_configuration(&mut buffer).unwrap();
    assert_eq!(
        buffer[..size],
        console.platform_config.get("/file").unwrap()
    );
    assert_eq!(store.read_firmware_debug(&mut buffer[..6]), Ok(6));
}
