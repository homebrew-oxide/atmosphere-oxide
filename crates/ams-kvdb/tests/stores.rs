// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

#[path = "../../ams-fssrv-adapters/tests/common/tree.rs"]
mod tree;

use std::alloc::{AllocError, Allocator, Global, Layout};
use std::cell::Cell;
use std::ptr::NonNull;
use std::sync::Arc;

use ams_fs::*;
use ams_kvdb::archive::write_archive;
use ams_kvdb::*;
use ams_results::{fs, kvdb};
use tree::Tree;

const ARCHIVE: Path<'_> = Path::from_static("/db/imkvdb.arc");
const TEMPORARY: Path<'_> = Path::from_static("/db/imkvdb.tmp");
const DIRECTORY: Path<'_> = Path::from_static("/db");

fn tree() -> Arc<Tree> {
    let tree = Arc::new(Tree::new());
    tree.create_directory(DIRECTORY).unwrap();
    tree
}

fn read(tree: &Tree, path: Path<'_>) -> Vec<u8> {
    let file = tree.open_file(path, OpenMode::READ).unwrap();
    let mut bytes = vec![0; file.size().unwrap() as usize];
    file.read_exact(0, &mut bytes).unwrap();
    bytes
}

fn write(tree: &Tree, path: Path<'_>, bytes: &[u8]) {
    let _ = tree.delete_file(path);
    tree.create_file(path, bytes.len() as i64, CreateOption::empty())
        .unwrap();
    tree.open_file(path, OpenMode::WRITE)
        .unwrap()
        .write(0, bytes, WriteOption::empty())
        .unwrap();
}

/// Two entries in the layout of the structures `ArchiveHeader` and `ArchiveEntryHeader`.
const EXAMPLE: &[u8] = b"IMKV\0\0\0\0\x02\0\0\0\
    IMEN\x02\0\0\0\x03\0\0\0\x05\0one\
    IMEN\x02\0\0\0\x01\0\0\0\x07\x01x";

#[test]
fn memory_stores_have_one_file() {
    let tree = tree();
    let mut store = MemoryKeyValueStore::<u16>::open(tree.clone(), DIRECTORY, 4).unwrap();
    // It is fine that there is no file.
    store.load().unwrap();
    assert!(store.is_empty());

    store.set(&0x107, b"x").unwrap();
    store.set(&5, b"two").unwrap();
    store.set(&5, b"one").unwrap();
    store.save().unwrap();
    assert_eq!(read(&tree, ARCHIVE), EXAMPLE);
    assert_eq!(tree.entry_type(TEMPORARY), Err(fs::PATH_NOT_FOUND));

    store.set(&6, b"lost").unwrap();
    store.load().unwrap();
    let entries: Vec<_> = store
        .entries()
        .iter()
        .map(|entry| (*entry.key(), entry.value()))
        .collect();
    assert_eq!(entries, [(5, &b"one"[..]), (0x107, b"x")]);

    store.remove(&5).unwrap();
    assert_eq!(store.remove(&5), Err(kvdb::KEY_NOT_FOUND));
    store.get_mut(&0x107).unwrap()[0] = b'y';
    store.save_destructively().unwrap();
    assert_eq!(read(&tree, ARCHIVE).len(), 0xC + 0xC + 3);

    let mut read_only = MemoryKeyValueStore::<u16>::open_read_only(tree, ARCHIVE, 1).unwrap();
    read_only.load().unwrap();
    assert_eq!(read_only.get(&0x107), Ok(&b"y"[..]));
    assert_eq!(read_only.save(), Err(fs::INVALID_MOUNT_NAME));
}

#[test]
fn memory_stores_check_what_they_open() {
    let tree = tree();
    write(&tree, ARCHIVE, EXAMPLE);
    let open = |path| MemoryKeyValueStore::<u16>::open(tree.clone(), path, 1).err();
    assert_eq!(open(ARCHIVE), Some(fs::PATH_NOT_FOUND));
    assert_eq!(open(TEMPORARY), Some(fs::PATH_NOT_FOUND));
    let open = |path| MemoryKeyValueStore::<u16>::open_read_only(tree.clone(), path, 1).err();
    assert_eq!(open(DIRECTORY), Some(fs::PATH_NOT_FOUND));
    assert_eq!(open(ARCHIVE), None);

    let mut store = MemoryKeyValueStore::<u16>::new(1).unwrap();
    assert_eq!(store.load(), Err(fs::INVALID_MOUNT_NAME));
    assert_eq!(store.save(), Err(fs::INVALID_MOUNT_NAME));
    // The format has no empty values.
    store.set(&1, b"").unwrap();
    assert_eq!(store.save(), Err(kvdb::INVALID_KEY_VALUE));
}

#[test]
fn damaged_archives_are_errors() {
    let tree = tree();
    let load = |bytes: &[u8], capacity| {
        write(&tree, ARCHIVE, bytes);
        let mut store =
            MemoryKeyValueStore::<u16>::open(tree.clone(), DIRECTORY, capacity).unwrap();
        store.load().map(|()| store.len())
    };
    assert_eq!(load(EXAMPLE, 2), Ok(2));
    assert_eq!(load(EXAMPLE, 1), Err(kvdb::OUT_OF_KEY_RESOURCE));
    let is_expected = |error| [kvdb::INVALID_KEY_VALUE, kvdb::ALLOCATION_FAILED].contains(&error);
    for length in 0..EXAMPLE.len() {
        let result = load(&EXAMPLE[..length], 2);
        assert!(result.is_err_and(is_expected), "{length}");
    }
    for index in 0..EXAMPLE.len() {
        for bit in 0..8 {
            let mut bytes = EXAMPLE.to_vec();
            bytes[index] ^= 1 << bit;
            // Changed keys, values and padding still are an archive.
            match load(&bytes, 2) {
                Ok(count) => assert!(count <= 2),
                Err(error) => assert!(is_expected(error)),
            }
        }
    }
}

#[test]
fn unsorted_archives_find_the_same_keys_as_the_original() {
    let tree = tree();
    let keys = [8_u16, 1, 6, 3, 5, 9, 2];
    let entries = keys.iter().map(|key| (bytemuck::bytes_of(key), &b"x"[..]));
    write(&tree, ARCHIVE, &write_archive(entries).unwrap());
    let mut store = MemoryKeyValueStore::<u16>::open(tree, DIRECTORY, 8).unwrap();
    store.load().unwrap();

    // The indices that `std::lower_bound` returns.
    let bounds = [0, 0, 2, 2, 4, 4, 5, 5, 5, 5, 7];
    for (key, bound) in bounds.into_iter().enumerate() {
        let entries = store.entries_from(&(key as u16));
        assert_eq!(keys.len() - entries.len(), bound, "{key}");
    }
}

/// Has a limit, like the heaps that programs give to their stores.
struct Limited(Cell<usize>);

// SAFETY: Everything goes to the global allocator, which upholds the contract.
unsafe impl Allocator for Limited {
    fn allocate(&self, layout: Layout) -> Result<NonNull<[u8]>, AllocError> {
        let left = self.0.get().checked_sub(layout.size()).ok_or(AllocError)?;
        self.0.set(left);
        Global.allocate(layout)
    }

    unsafe fn deallocate(&self, block: NonNull<u8>, layout: Layout) {
        self.0.set(self.0.get() + layout.size());
        // SAFETY: The block comes from this allocator.
        unsafe { Global.deallocate(block, layout) };
    }
}

#[test]
fn full_heaps_do_not_damage_memory_stores() {
    let heap = Limited(Cell::new(0x200));
    let error = MemoryKeyValueStore::<u32, _>::new_in(0x100, &heap).err();
    assert_eq!(error, Some(kvdb::ALLOCATION_FAILED));

    let mut store = MemoryKeyValueStore::new_in(4, &heap).unwrap();
    let left = heap.0.get();
    store.set(&1_u32, &vec![1; left / 2]).unwrap();
    let result = store.set(&2, &vec![2; left / 2 + 1]);
    assert_eq!(result, Err(kvdb::ALLOCATION_FAILED));
    assert_eq!(store.get(&1), Ok(&vec![1; left / 2][..]));
    assert_eq!(store.len(), 1);

    // The new value of a key can take the place of the old one.
    store.set(&1, &vec![3; left]).unwrap();
    assert_eq!(store.get(&1), Ok(&vec![3; left][..]));
    let result = store.set(&1, &vec![4; left + 1]);
    assert_eq!(result, Err(kvdb::ALLOCATION_FAILED));
    assert!(store.is_empty());
    store.set(&1, b"5").unwrap();
    drop(store);
    assert_eq!(heap.0.get(), 0x200);
}

#[test]
fn file_stores_have_a_file_for_each_key() {
    let tree = tree();
    let store = FileKeyValueStore::open(tree.clone(), DIRECTORY).unwrap();
    store.set(&[0x01, 0xAB], b"value").unwrap();
    let path = Path::from_static("/db/01ab.val");
    assert_eq!(read(&tree, path), b"value");

    let mut value = [0; 8];
    assert_eq!(store.get(&[0x01, 0xAB], &mut value), Ok(5));
    assert_eq!(&value[..5], b"value");
    assert_eq!(store.value_size(&[0x01, 0xAB]), Ok(5));
    assert_eq!(store.get_value::<[u8; 5]>(&[0x01, 0xAB]), Ok(*b"value"));
    assert_eq!(
        store.get_value::<[u8; 6]>(&[0x01, 0xAB]),
        Err(kvdb::INVALID_KEY_VALUE)
    );
    assert_eq!(
        store.get(&[0x01, 0xAB], &mut value[..4]),
        Err(kvdb::BUFFER_INSUFFICIENT)
    );
    assert_eq!(store.get(&[0x01], &mut value), Err(kvdb::KEY_NOT_FOUND));
    assert_eq!(store.value_size(&[0x01]), Err(kvdb::KEY_NOT_FOUND));
    assert_eq!(store.remove(&[0x01]), Err(kvdb::KEY_NOT_FOUND));
    store.remove(&[0x01, 0xAB]).unwrap();
    assert_eq!(tree.entry_type(path), Err(fs::PATH_NOT_FOUND));

    let key = [0xFF; FileKeyValueStore::KEY_SIZE_MAX + 1];
    assert_eq!(store.set(&key, b"value"), Err(kvdb::OUT_OF_KEY_RESOURCE));
    store.set(&key[1..], b"value").unwrap();
    assert_eq!(store.value_size(&key[1..]), Ok(5));

    // The root directory needs no other slash.
    let store = FileKeyValueStore::open(tree.clone(), Path::ROOT).unwrap();
    store.set(&[1], b"1").unwrap();
    assert_eq!(read(&tree, Path::from_static("/01.val")), b"1");
}

#[test]
fn file_stores_can_have_a_cache() {
    let tree = tree();
    let open = |size, capacity| {
        FileKeyValueStore::open_with_cache(tree.clone(), DIRECTORY, size, capacity)
    };
    assert_eq!(open(0x98 * 2 - 1, 2).err(), Some(kvdb::BUFFER_INSUFFICIENT));

    let store = open(0x98 * 2 + 8, 2).unwrap();
    let mut value = [0; 0x10];
    let mut transfers = |key: u8| {
        tree.transfers.lock().unwrap().clear();
        store.get(&[key], &mut value).unwrap();
        tree.transfers.lock().unwrap().len()
    };
    for key in 0..3 {
        store.set(&[key], &[key; 4]).unwrap();
    }
    store.set(&[3], &[3; 9]).unwrap();
    // The third value replaces both others, and the fourth never fits.
    assert_eq!([0, 0, 1, 1, 0].map(&mut transfers), [1, 0, 1, 0, 0]);
    assert_eq!([2, 2, 0, 1].map(&mut transfers), [1, 0, 1, 1]);
    assert_eq!([3, 3, 1].map(&mut transfers), [1, 1, 1]);
    // A change of a key that is there empties the cache.
    store.set(&[1], b"new").unwrap();
    assert_eq!(store.value_size(&[1]), Ok(3));
    assert_eq!(store.get(&[1], &mut value), Ok(3));
    assert_eq!(&value[..3], b"new");
}

type Cached = FileKeyValueCache<u16, 3>;

#[test]
fn caches_drop_what_nobody_uses() {
    let tree = tree();
    assert_eq!(Cached::check(&tree, DIRECTORY), Err(kvdb::NOT_CREATED));
    Cached::create(&tree, DIRECTORY).unwrap();
    Cached::check(&tree, DIRECTORY).unwrap();
    let mut cache = Cached::open(tree.clone(), DIRECTORY).unwrap();

    for key in [1, 2, 3] {
        cache.set(&key, &[key as u8; 4]).unwrap();
    }
    assert_eq!(cache.get_value::<[u8; 4]>(&1), Ok([1; 4]));
    cache.set(&4, b"4").unwrap();
    assert_eq!(cache.keys(), [3, 1, 4]);
    assert_eq!(cache.value_size(&2), Err(kvdb::KEY_NOT_FOUND));
    cache.set(&3, b"new").unwrap();
    assert_eq!(
        read(&tree, Path::from_static("/db/lru_list.dat")),
        [3, 0, 0, 0, 1, 0, 4, 0, 3, 0]
    );

    let mut cache = Cached::open(tree.clone(), DIRECTORY).unwrap();
    assert_eq!(cache.keys(), [1, 4, 3]);
    cache.remove(&4).unwrap();
    assert!(!cache.contains(&4));

    // The value only fits without all others.
    *tree.space.lock().unwrap() = Some(10 + 8);
    cache.set(&9, &[9; 8]).unwrap();
    assert_eq!(cache.keys(), [9]);
    assert_eq!(
        cache.set(&10, &[9; 9]),
        Err(fs::NOT_ENOUGH_FREE_SPACE.into())
    );
    assert!(cache.is_empty());
    assert!(Cached::open(tree.clone(), DIRECTORY).unwrap().is_empty());

    cache.set(&1, b"1").unwrap();
    cache.clear().unwrap();
    assert_eq!(cache.value_size(&1), Err(kvdb::KEY_NOT_FOUND));
}

#[test]
fn damaged_caches_are_errors() {
    let tree = tree();
    let list = Path::from_static("/db/lru_list.dat");
    write(&tree, list, &[0; 10]);
    let check = || Cached::check(&tree, DIRECTORY);
    assert_eq!(check(), Err(kvdb::INVALID_FILESYSTEM_STATE));
    write(&tree, Path::from_static("/db/kvs"), &[]);
    assert_eq!(check(), Err(kvdb::INVALID_FILESYSTEM_STATE));

    let open = || Cached::open(tree.clone(), DIRECTORY).err();
    assert_eq!(open(), None);
    write(&tree, list, &[4, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(open(), Some(kvdb::INVALID_FILESYSTEM_STATE));
    write(&tree, list, &[1, 0, 0, 0]);
    assert_eq!(open(), Some(fs::OUT_OF_RANGE));
}

#[test]
fn strings_have_a_limit() {
    let mut string = BoundedString::<8>::new(b"abc\0ignored");
    assert_eq!((string.len(), string.is_empty()), (3, false));
    string.push_format(format_args!("{:04}", 5));
    assert_eq!(string.as_buffer(), b"abc0005\0");
    assert_eq!(string, BoundedString::format(format_args!("abc0005")));
    assert_eq!(format!("{string} {string:?}"), "abc0005 \"abc0005\"");
    assert_eq!(BoundedString::<8>::default().to_string(), "");
    assert!(std::panic::catch_unwind(move || string.push(b"x")).is_err());
    assert!(std::panic::catch_unwind(move || string.sub_string(3..8)).is_err());
}
