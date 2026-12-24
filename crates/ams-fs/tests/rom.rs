// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_fs::rom::*;
use ams_fs::{MemoryStorage, Storage};
use ams_results::{Result, fs};

type Table = HierarchicalRomFileTable<Box<dyn Storage>>;

/// The bytes of a table: directory buckets, directories, file buckets and files.
type Parts = [Vec<u8>; 4];

fn open(parts: &Parts) -> Table {
    let [directory_buckets, directories, file_buckets, files] = parts
        .clone()
        .map(|part| Box::new(MemoryStorage::new(part)) as Box<dyn Storage>);
    Table::new(directory_buckets, directories, file_buckets, files).unwrap()
}

/// Calls `build` with an empty table and returns the bytes afterwards.
fn build(
    sizes: [usize; 4],
    build: impl FnOnce(&mut HierarchicalRomFileTable<&MemoryStorage<Vec<u8>>>),
) -> Parts {
    let storages = sizes.map(|size| MemoryStorage::new(vec![0; size]));
    let [directory_buckets, directories, file_buckets, files] = &storages;
    HierarchicalRomFileTable::format(&directory_buckets, &file_buckets).unwrap();
    let mut table =
        HierarchicalRomFileTable::new(directory_buckets, directories, file_buckets, files).unwrap();
    table.create_root_directory().unwrap();
    build(&mut table);
    storages.map(MemoryStorage::into_inner)
}

fn sample() -> Parts {
    build([0x2C, 0x6C, 0x34, 0x94], |table| {
        let mut size = 0;
        let mut info = || {
            size += 1;
            RomFileInfo {
                offset: size << 33 | size,
                size: size * 7,
            }
        };
        assert_eq!(table.create_directory(b"/font"), Ok(RomDirectoryId(0x18)));
        assert_eq!(table.create_directory(b"/a"), Ok(RomDirectoryId(0x34)));
        assert_eq!(table.create_file(b"/font/latin", info()), Ok(RomFileId(0)));
        assert_eq!(
            table.create_file(b"/font/kana", info()),
            Ok(RomFileId(0x28))
        );
        assert_eq!(table.create_file(b"/top", info()), Ok(RomFileId(0x4C)));
        assert_eq!(
            table.create_directory(b"/font/old"),
            Ok(RomDirectoryId(0x50))
        );
        assert_eq!(
            table.create_file(b"/font/old/x", info()),
            Ok(RomFileId(0x70))
        );
        assert_eq!(table.total_entry_sizes(), (0x6C, 0x94));
    })
}

fn list(table: &Table, path: &[u8]) -> Result<Vec<String>> {
    let mut position = table.find_open(path)?;
    let mut name = [0; MAX_PATH_LENGTH];
    let mut names = Vec::new();
    while let Some(name) = table.find_next_directory(&mut position, &mut name)? {
        names.push(format!("{}/", String::from_utf8_lossy(name)));
    }
    while let Some((name, info)) = table.find_next_file(&mut position, &mut name)? {
        names.push(format!("{} {}", String::from_utf8_lossy(name), info.size));
    }
    Ok(names)
}

/// The bytes come from the upstream table after the same calls.
#[test]
fn tables_have_the_known_layout() {
    let hex = |bytes: Vec<u8>| -> String { bytes.iter().map(|b| format!("{b:02x}")).collect() };
    let [directory_buckets, directories, file_buckets, files] = sample().map(hex);
    assert_eq!(
        directory_buckets,
        "ffffffffffffffff34000000ffffffff500000000000000018000000ffffffffffffffffffffffffffffffff"
    );
    assert_eq!(
        directories,
        "00000000ffffffff180000004c000000ffffffff0000000000000000340000005000000000000000ffffffff\
         04000000666f6e7400000000ffffffffffffffffffffffffffffffff010000006100000018000000ffffffff\
         ffffffff70000000ffffffff030000006f6c6400"
    );
    assert_eq!(
        file_buckets,
        "ffffffff4c000000ffffffff28000000ffffffffffffffffffffffff70000000ffffffff00000000ffffffff\
         ffffffffffffffff"
    );
    assert_eq!(
        files,
        "180000002800000001000000020000000700000000000000ffffffff050000006c6174696e00000018000000\
         ffffffff02000000040000000e00000000000000ffffffff040000006b616e6100000000ffffffff03000000\
         060000001500000000000000ffffffff03000000746f700050000000ffffffff04000000080000001c000000\
         00000000ffffffff0100000078000000"
    );
}

/// The results are the ones of the upstream table.
#[test]
fn paths_are_resolved() {
    let table = open(&sample());

    let info = |number: i64| {
        Ok(RomFileInfo {
            offset: number << 33 | number,
            size: number * 7,
        })
    };
    let files: &[(&str, Result<RomFileInfo>)] = &[
        ("/font/latin", info(1)),
        ("//font//./kana", info(2)),
        ("/font/old/../kana", info(2)),
        ("/a/../font/old/../../top", info(3)),
        ("/font/old/x", info(4)),
        ("font/latin", Err(fs::DBM_INVALID_PATH_FORMAT)),
        ("", Err(fs::DBM_INVALID_PATH_FORMAT)),
        ("/", Err(fs::DBM_INVALID_OPERATION)),
        ("/font", Err(fs::DBM_INVALID_OPERATION)),
        ("/font/latin/", Err(fs::DBM_INVALID_OPERATION)),
        ("/font/none", Err(fs::DBM_FILE_NOT_FOUND)),
        ("/none/latin", Err(fs::DBM_DIRECTORY_NOT_FOUND)),
        ("/top/latin", Err(fs::DBM_NOT_FOUND.into())),
        ("/../top", Err(fs::DIRECTORY_UNOBTAINABLE)),
        ("/a/../../top", Err(fs::DIRECTORY_UNOBTAINABLE)),
    ];
    for (path, expected) in files {
        assert_eq!(&table.open_file(path.as_bytes()), expected, "{path}");
    }

    let directories: &[(&str, Result<u32>)] = &[
        ("/", Ok(0)),
        ("/.", Ok(0)),
        ("/font", Ok(0x18)),
        ("/font/", Ok(0x18)),
        ("/font/old/..", Ok(0x18)),
        ("/font/old/.", Ok(0x50)),
        ("/a/../font/./old", Ok(0x50)),
        ("/..", Err(fs::DIRECTORY_UNOBTAINABLE)),
        ("/top", Err(fs::DBM_INVALID_OPERATION)),
        ("/none", Err(fs::DBM_DIRECTORY_NOT_FOUND)),
    ];
    for (path, expected) in directories {
        let id = table.directory_id(path.as_bytes()).map(|id| id.0);
        assert_eq!(&id, expected, "{path}");
    }

    let long = |length| [b"/".as_slice(), &vec![b'n'; length]].concat();
    assert_eq!(table.open_file(&long(0x300)), Err(fs::DBM_FILE_NOT_FOUND));
    assert_eq!(
        table.open_file(&long(0x301)),
        Err(fs::DBM_DIRECTORY_NAME_TOO_LONG)
    );
}

#[test]
fn entries_are_listed_in_order() {
    let table = open(&sample());
    assert_eq!(list(&table, b"/").unwrap(), ["font/", "a/", "top 21"]);
    assert_eq!(
        list(&table, b"/font").unwrap(),
        ["old/", "latin 7", "kana 14"]
    );
    assert!(list(&table, b"/a").unwrap().is_empty());

    let id = table.file_id(b"/font/kana").unwrap();
    assert_eq!(table.open_file_by_id(id).unwrap().size, 14);
    let id = table.directory_id(b"/font/old").unwrap();
    let mut position = table.find_open_by_id(id).unwrap();
    let mut name = [0; MAX_PATH_LENGTH];
    let (name, _) = table
        .find_next_file(&mut position, &mut name)
        .unwrap()
        .unwrap();
    assert_eq!(name, b"x");
}

#[test]
fn new_entries_need_a_free_name_and_space() {
    build([4, 0x34, 4, 0x40], |table| {
        let info = RomFileInfo::default();
        assert_eq!(table.create_directory(b"/dir"), Ok(RomDirectoryId(0x18)));
        assert_eq!(table.create_directory(b"/dir"), Err(fs::DBM_ALREADY_EXISTS));
        assert_eq!(
            table.create_file(b"/dir", info),
            Err(fs::DBM_ALREADY_EXISTS)
        );
        assert_eq!(
            table.create_directory(b"/b"),
            Err(fs::DBM_DIRECTORY_ENTRY_FULL)
        );
        assert_eq!(table.create_file(b"/file", info), Ok(RomFileId(0)));
        assert_eq!(table.create_file(b"/b", info), Err(fs::DBM_FILE_ENTRY_FULL));
    });
    assert_eq!(Table::directory_bucket_storage_size(3), 12);
    assert_eq!(Table::directory_entry_size(5), 0x20);
    assert_eq!(Table::file_bucket_storage_size(3), 12);
    assert_eq!(Table::file_entry_size(4), 0x24);
}

#[test]
fn images_tell_where_the_tables_are() {
    let parts = sample();
    let mut image = vec![0; 0x50];
    let mut ranges = [(0, 0); 4];
    for (part, range) in parts.iter().zip(&mut ranges) {
        *range = (image.len() as i64, part.len() as i64);
        image.extend(part);
    }
    let information = RomFileSystemInformation {
        size: 0x50,
        directory_bucket_offset: ranges[0].0,
        directory_bucket_size: ranges[0].1,
        directory_entry_offset: ranges[1].0,
        directory_entry_size: ranges[1].1,
        file_bucket_offset: ranges[2].0,
        file_bucket_size: ranges[2].1,
        file_entry_offset: ranges[3].0,
        file_entry_size: ranges[3].1,
        body_offset: image.len() as i64,
    };
    let image = MemoryStorage::new(image);
    let table = HierarchicalRomFileTable::from_image(&image, &information).unwrap();
    assert_eq!(table.open_file(b"/font/latin").unwrap().size, 7);

    let error = |change: fn(&mut RomFileSystemInformation)| {
        let mut information = information;
        change(&mut information);
        HierarchicalRomFileTable::from_image(&image, &information)
            .and_then(|table| table.open_file(b"/font/latin"))
            .unwrap_err()
    };
    let out_of_range = fs::OUT_OF_RANGE;
    assert_eq!(error(|i| i.file_entry_offset = -1), fs::INVALID_OFFSET);
    assert_eq!(error(|i| i.file_entry_size = -1), fs::INVALID_SIZE);
    assert_eq!(error(|i| i.directory_entry_offset = i64::MAX), out_of_range);
    assert_eq!(error(|i| i.directory_bucket_offset = 0x1000), out_of_range);
    assert_eq!(error(|i| i.directory_bucket_size = 0), out_of_range);
    assert_eq!(error(|i| i.directory_entry_size = 0x10), out_of_range);
}

fn set(part: &mut [u8], offset: usize, value: u32) {
    part[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

#[test]
fn damaged_lists_end() {
    let damaged = fs::INVALID_ROM_KEY_VALUE_LIST_ELEMENT_INDEX;

    // The next directory with the bucket of "/a" is itself.
    let mut parts = sample();
    set(&mut parts[1], 0x34 + 0x10, 0x34);
    assert_eq!(open(&parts).directory_id(b"/a"), Ok(RomDirectoryId(0x34)));
    for bucket in 0..11 {
        set(&mut parts[0], bucket * 4, 0x34);
    }
    assert_eq!(open(&parts).directory_id(b"/a"), Err(damaged));

    // The files of "/font" are a circle.
    let mut parts = sample();
    set(&mut parts[3], 0x28 + 4, 0);
    assert_eq!(list(&open(&parts), b"/font"), Err(damaged));

    // A name that no path can have.
    let mut parts = sample();
    set(&mut parts[1], 0x34 + 0x14, 0x301);
    assert_eq!(open(&parts).directory_id(b"/a"), Err(fs::OUT_OF_RANGE));
    parts[1].resize(0x34 + 0x18 + 0x301, 0);
    assert_eq!(open(&parts).directory_id(b"/a"), Err(damaged));

    // Positions and names after the end.
    let mut parts = sample();
    set(&mut parts[1], 0x34 + 0x14, 0x300);
    assert_eq!(open(&parts).directory_id(b"/a"), Err(fs::OUT_OF_RANGE));
    let mut parts = sample();
    set(&mut parts[1], 0x18 + 0xC, 0x1000);
    assert_eq!(list(&open(&parts), b"/font"), Err(fs::OUT_OF_RANGE));
}

#[test]
fn random_damage_never_panics() {
    let valid = sample();
    // A linear congruential generator is enough to spread the damage.
    let mut state = 1_u32;
    let mut random = |limit: usize| {
        state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (state >> 8) as usize % limit
    };
    let interesting = [
        0,
        1,
        0x18,
        0x28,
        0x34,
        0x4C,
        0x50,
        0x70,
        0x300,
        0x301,
        u32::MAX,
    ];
    for _ in 0..2000 {
        let mut parts = valid.clone();
        for _ in 0..1 + random(4) {
            let part = &mut parts[random(4)];
            let offset = random(part.len() / 4) * 4;
            set(part, offset, interesting[random(interesting.len())]);
        }
        let mut table = open(&parts);
        for path in [&b"/"[..], b"/font", b"/font/old", b"/font/../a/."] {
            let _ = list(&table, path);
            let _ = table.directory_id(path);
        }
        for path in [&b"/font/latin"[..], b"/font/old/x", b"/font/old/../../top"] {
            let _ = table.open_file(path);
            let _ = table.file_id(path);
        }
        let _ = table.create_directory(b"/font/new");
        let _ = table.create_file(b"/font/file", RomFileInfo::default());
    }
}
