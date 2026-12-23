// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use ams_fs::{BisPartitionId, FileSystem, OperationId, Storage};
use ams_fs_mock::MockFileSystem;
use ams_ncm_types::{ContentMetaKey, ContentMetaType, SystemDataId};
use ams_results::{Result, fs, updater};
use ams_updater::*;

const BOOT0: BisPartitionId = BisPartitionId::BOOT_PARTITION_1_ROOT;
const BOOT1: BisPartitionId = BisPartitionId::BOOT_PARTITION_2_ROOT;
const PACKAGE2: [BisPartitionId; 4] = [
    BisPartitionId::BOOT_CONFIG_AND_PACKAGE_2_PART_1,
    BisPartitionId::BOOT_CONFIG_AND_PACKAGE_2_PART_2,
    BisPartitionId::BOOT_CONFIG_AND_PACKAGE_2_PART_3,
    BisPartitionId::BOOT_CONFIG_AND_PACKAGE_2_PART_4,
];

const SAVE: usize = 0xF_C000;
const EKS: usize = 0x18_0000;
const PACKAGE1_SIZE: usize = 0x4_0000;
const ERISTA_KEY: usize = 0x210;
const MARIKO_KEY: usize = 0x10;
const CUSTOM_KEY: [u8; 0x100] = [0xC5; 0x100];

const ID: SystemDataId = SystemDataId::BOOT_IMAGE_PACKAGE;
const SAFE_ID: SystemDataId = SystemDataId::BOOT_IMAGE_PACKAGE_SAFE;

#[repr(align(0x1000))]
struct Work([u8; 0x1_0000]);

/// A console whose storage is full of 0xFF at first.
struct State {
    partitions: BTreeMap<u32, Vec<u8>>,
    packages: BTreeMap<u64, MockFileSystem>,
    /// The ID of each installed package, and whether it is for exFAT.
    installed: Vec<(ContentMetaType, u64, bool)>,
    /// The partition, the offset and the size of each write.
    writes: Vec<(BisPartitionId, usize, usize)>,
    /// Lets writes fail after this number of them.
    write_limit: usize,
    is_rcm_bug_patched: bool,
}

#[derive(Clone)]
struct Console(Arc<Mutex<State>>);

struct PartitionStorage {
    console: Console,
    id: BisPartitionId,
}

impl Storage for PartitionStorage {
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        assert_eq!((offset % 0x200, buffer.len() % 0x200), (0, 0));
        let state = self.console.0.lock().unwrap();
        let bytes = &state.partitions[&self.id.0][offset as usize..];
        buffer.copy_from_slice(&bytes[..buffer.len()]);
        Ok(())
    }

    fn write(&self, offset: i64, buffer: &[u8]) -> Result {
        assert_eq!((offset % 0x200, buffer.len() % 0x200), (0, 0));
        let mut state = self.console.0.lock().unwrap();
        if state.writes.len() == state.write_limit {
            return Err(fs::TARGET_LOCKED);
        }
        state.writes.push((self.id, offset as usize, buffer.len()));
        let partition = state.partitions.get_mut(&self.id.0).unwrap();
        partition[offset as usize..][..buffer.len()].copy_from_slice(buffer);
        Ok(())
    }

    fn flush(&self) -> Result {
        unreachable!()
    }

    fn set_size(&self, _size: i64) -> Result {
        unreachable!()
    }

    fn size(&self) -> Result<i64> {
        unreachable!()
    }

    fn operate_range(
        &self,
        _output: &mut [u8],
        _operation: OperationId,
        _offset: i64,
        _size: i64,
        _input: &[u8],
    ) -> Result {
        unreachable!()
    }
}

impl Platform for Console {
    fn open_bis_partition(&self, id: BisPartitionId) -> Result<Box<dyn Storage>> {
        let console = self.clone();
        Ok(Box::new(PartitionStorage { console, id }))
    }

    fn open_system_data(&self, id: SystemDataId) -> Result<Box<dyn FileSystem>> {
        let state = self.0.lock().unwrap();
        let package = state.packages.get(&id.0).ok_or(fs::TARGET_NOT_FOUND)?;
        Ok(Box::new(package.clone()))
    }

    fn list_content_metas(
        &self,
        content_type: ContentMetaType,
        keys: &mut [ContentMetaKey],
    ) -> Result<usize> {
        let state = self.0.lock().unwrap();
        let installed = state
            .installed
            .iter()
            .filter(|(kind, ..)| *kind == content_type);
        for (key, &(kind, id, _)) in keys.iter_mut().zip(installed.clone()) {
            *key = ContentMetaKey::new(id, 0, kind);
        }
        Ok(installed.count())
    }

    fn includes_exfat_driver(&self, key: &ContentMetaKey) -> Result<bool> {
        let state = self.0.lock().unwrap();
        let entry = state.installed.iter().find(|(_, id, _)| *id == key.id);
        Ok(entry.expect("the key is not in the list").2)
    }

    fn is_rcm_bug_patched(&self) -> bool {
        self.0.lock().unwrap().is_rcm_bug_patched
    }
}

/// Makes bytes that differ for every image and every place in it.
fn pattern(seed: usize, size: usize) -> Vec<u8> {
    let bytes = (0..size).map(|at| (at * 7 + at / 0x200 + seed) as u8);
    bytes.collect()
}

fn package(directory: &str, bct_version: u32) -> MockFileSystem {
    let mut bct = pattern(1, BCT_SIZE);
    bct[0x2330..0x2334].copy_from_slice(&bct_version.to_le_bytes());
    let files = MockFileSystem::new();
    files
        .add(&format!("/{directory}/bct"), bct)
        .add(&format!("/{directory}/package1"), pattern(2, 0x1_2345))
        .add(&format!("/{directory}/package2"), pattern(3, 0x2_0000));
    files
}

impl Console {
    fn new() -> Self {
        let partition = |size| vec![0xFF; size];
        let mut boot0 = partition(0x40_0000);
        boot0[EKS..][..EKS_SIZE].copy_from_slice(&pattern(9, EKS_SIZE));
        let mut partitions = BTreeMap::from([(BOOT0.0, boot0), (BOOT1.0, partition(0x40_0000))]);
        partitions.extend(PACKAGE2.map(|id| (id.0, partition(0x80_0000))));
        Self(Arc::new(Mutex::new(State {
            partitions,
            packages: BTreeMap::from([(ID.0, package("nx", 5)), (SAFE_ID.0, package("nx", 5))]),
            installed: vec![
                (ContentMetaType::BOOT_IMAGE_PACKAGE, ID.0, false),
                (ContentMetaType::BOOT_IMAGE_PACKAGE_SAFE, SAFE_ID.0, false),
            ],
            writes: Vec::new(),
            write_limit: usize::MAX,
            is_rcm_bug_patched: false,
        })))
    }

    fn with<T>(
        &self,
        update_type: BootImageUpdateType,
        run: impl FnOnce(&mut Updater<'_, Console>) -> T,
    ) -> T {
        let mut work = Box::new(Work([0xAA; _]));
        let updater = Updater::new(self.clone(), update_type, &CUSTOM_KEY, &mut work.0);
        run(&mut updater.unwrap())
    }

    fn update(&self, update_type: BootImageUpdateType, mode: BootModeType) -> Result {
        let id = match mode {
            BootModeType::Normal => ID,
            BootModeType::Safe => SAFE_ID,
        };
        self.with(update_type, |updater| updater.update_from_package(id, mode))
    }

    fn verify_and_repair(&self) -> Result<Repaired> {
        self.with(BootImageUpdateType::Erista, |updater| {
            updater.verify_and_repair()
        })
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap()
    }

    fn bytes(&self, id: BisPartitionId, offset: usize, size: usize) -> Vec<u8> {
        self.state().partitions[&id.0][offset..][..size].to_vec()
    }

    fn set(&self, id: BisPartitionId, offset: usize, bytes: &[u8]) {
        let mut state = self.state();
        let partition = state.partitions.get_mut(&id.0).unwrap();
        partition[offset..][..bytes.len()].copy_from_slice(bytes);
    }

    fn flags(&self) -> [u8; 2] {
        self.bytes(BOOT0, SAVE, 2).try_into().unwrap()
    }
}

/// Returns the boot configuration of the package with the key block of the console.
fn erista_bct(version: usize) -> Vec<u8> {
    let mut bct = pattern(1, BCT_SIZE);
    bct[0x2330..0x2334].copy_from_slice(&(version as u32).to_le_bytes());
    let entry = version.saturating_sub(1) * EKS_ENTRY_SIZE;
    bct[0x450..0x500].copy_from_slice(&pattern(9, EKS_SIZE)[entry..][..EKS_BLOB_SIZE]);
    bct
}

fn assert_package1(console: &Console, id: BisPartitionId, offset: usize) {
    let mut expected = pattern(2, 0x1_2345);
    expected.resize(PACKAGE1_SIZE, 0);
    assert!(console.bytes(id, offset, PACKAGE1_SIZE) == expected);
}

fn assert_package2(console: &Console, id: BisPartitionId) {
    assert!(console.bytes(id, 0, 0x4000) == [0xFF; 0x4000]);
    assert!(console.bytes(id, 0x4000, 0x2_0000) == pattern(3, 0x2_0000));
    assert!(console.bytes(id, 0x2_4000, 0x200) == [0xFF; 0x200]);
}

#[test]
fn the_work_buffer_has_to_fit() {
    let mut work = Box::new(Work([0; _]));
    let mut check = |start: usize, end: usize| {
        let work = &mut work.0[start..end];
        let update_type = BootImageUpdateType::Erista;
        Updater::new(Console::new(), update_type, &CUSTOM_KEY, work).err()
    };
    assert_eq!(check(0, 0x8000), None);
    assert_eq!(check(0x1000, 0x9200), None);
    assert_eq!(check(0, 0x7E00), Some(updater::TOO_SMALL_WORK_BUFFER));
    assert_eq!(check(0x200, 0x8200), Some(updater::NOT_ALIGNED_WORK_BUFFER));
    assert_eq!(check(0, 0x8100), Some(updater::NOT_ALIGNED_WORK_BUFFER));
}

#[test]
fn updates_every_image_of_a_mode() {
    let console = Console::new();
    console.state().is_rcm_bug_patched = true;
    console
        .update(BootImageUpdateType::Erista, BootModeType::Normal)
        .unwrap();
    assert!(console.bytes(BOOT0, 0, BCT_SIZE) == erista_bct(5));
    assert!(console.bytes(BOOT0, 2 * BCT_SIZE, BCT_SIZE) == erista_bct(5));
    assert_package1(&console, BOOT0, 0x10_0000);
    assert_package1(&console, BOOT0, 0x14_0000);
    assert_package2(&console, PACKAGE2[0]);
    assert_package2(&console, PACKAGE2[1]);

    // The other mode is as before.
    assert!(console.bytes(BOOT0, BCT_SIZE, BCT_SIZE) == [0xFF; BCT_SIZE]);
    assert!(console.bytes(BOOT0, 3 * BCT_SIZE, BCT_SIZE) == [0xFF; BCT_SIZE]);
    assert!(console.bytes(PACKAGE2[2], 0x4000, 0x200) == [0xFF; 0x200]);

    console
        .update(BootImageUpdateType::Erista, BootModeType::Safe)
        .unwrap();
    assert!(console.bytes(BOOT0, BCT_SIZE, BCT_SIZE) == erista_bct(5));
    assert!(console.bytes(BOOT0, 3 * BCT_SIZE, BCT_SIZE) == erista_bct(5));
    assert_package1(&console, BOOT1, 0);
    assert_package1(&console, BOOT1, 0x4_0000);
    assert_package2(&console, PACKAGE2[2]);
    assert_package2(&console, PACKAGE2[3]);
    assert!(console.bytes(BOOT1, 0x8_0000, 0x200) == [0xFF; 0x200]);
}

#[test]
fn the_main_copies_are_last() {
    let first_writes = |console: &Console| {
        let writes = console.state().writes.clone();
        let regions = writes.into_iter().map(|(id, offset, _)| match id {
            BOOT0 if offset < SAVE => (id, offset),
            BOOT0 | BOOT1 => (id, offset & !(PACKAGE1_SIZE - 1)),
            _ => (id, 0x4000),
        });
        let mut regions: Vec<_> = regions.collect();
        regions.dedup();
        regions
    };

    let console = Console::new();
    console
        .update(BootImageUpdateType::Erista, BootModeType::Normal)
        .unwrap();
    let expected = [
        (BOOT0, 0x14_0000),
        (PACKAGE2[1], 0x4000),
        (BOOT0, 2 * BCT_SIZE),
        (BOOT0, 0),
        (PACKAGE2[0], 0x4000),
        (BOOT0, 0x10_0000),
    ];
    assert_eq!(first_writes(&console), expected);

    console.state().writes.clear();
    console
        .update(BootImageUpdateType::Erista, BootModeType::Safe)
        .unwrap();
    let expected = [
        (BOOT1, 0x4_0000),
        (PACKAGE2[3], 0x4000),
        (BOOT0, 3 * BCT_SIZE),
        (BOOT0, BCT_SIZE),
        (PACKAGE2[2], 0x4000),
        (BOOT1, 0),
    ];
    assert_eq!(first_writes(&console), expected);
}

#[test]
fn an_erista_console_keeps_its_invalid_public_key() {
    let console = Console::new();
    console
        .update(BootImageUpdateType::Erista, BootModeType::Normal)
        .unwrap();
    let mut expected = erista_bct(5);
    expected[ERISTA_KEY..][..0x100].fill(0xFF);
    assert!(console.bytes(BOOT0, 0, BCT_SIZE) == expected);
    assert!(console.bytes(BOOT0, 2 * BCT_SIZE, BCT_SIZE) == expected);
}

#[test]
fn the_version_selects_the_key_block() {
    for version in [0, 1, 0x20] {
        let console = Console::new();
        let mut state = console.state();
        state.is_rcm_bug_patched = true;
        state.packages.insert(ID.0, package("nx", version));
        drop(state);
        console
            .update(BootImageUpdateType::Erista, BootModeType::Normal)
            .unwrap();
        assert!(console.bytes(BOOT0, 0, BCT_SIZE) == erista_bct(version as usize));
    }
}

#[test]
fn a_mariko_console_gets_the_files_as_they_are() {
    for directory in ["a", "nx"] {
        let console = Console::new();
        let files = package(directory, 0x1234_5678);
        let bct = files.get(&format!("/{directory}/bct")).unwrap();
        console.state().packages.insert(ID.0, files.clone());
        if directory == "a" {
            files.add("/nx/bct", b"for another console");
        }
        console
            .update(BootImageUpdateType::Mariko, BootModeType::Normal)
            .unwrap();
        assert!(console.bytes(BOOT0, 0, BCT_SIZE) == bct);
        assert!(console.bytes(BOOT0, 2 * BCT_SIZE, BCT_SIZE) == bct);
        assert_package1(&console, BOOT0, 0x10_0000);
    }
}

#[test]
fn a_custom_public_key_protects_the_main_configurations() {
    let cases = [
        (BootImageUpdateType::Erista, ERISTA_KEY, "nx"),
        (BootImageUpdateType::Mariko, MARIKO_KEY, "a"),
    ];
    for (update_type, offset, directory) in cases {
        let console = Console::new();
        console.state().packages.insert(ID.0, package(directory, 5));
        console.set(BOOT0, offset, &CUSTOM_KEY);
        console.set(BOOT0, BCT_SIZE + offset, &CUSTOM_KEY);
        let main = console.bytes(BOOT0, 0, BCT_SIZE);
        console.update(update_type, BootModeType::Normal).unwrap();
        assert!(console.bytes(BOOT0, 0, BCT_SIZE) == main);
        assert_ne!(console.bytes(BOOT0, 2 * BCT_SIZE, 1), [0xFF]);

        // Both modes need the key.
        console.set(BOOT0, BCT_SIZE + offset, &[0]);
        console.update(update_type, BootModeType::Normal).unwrap();
        assert!(console.bytes(BOOT0, 0, BCT_SIZE) != main);
    }
}

#[test]
fn only_marked_modes_are_checked() {
    let console = Console::new();
    console.set(BOOT0, SAVE, &[0, 0]);
    assert_eq!(console.verify_and_repair(), Ok(Repaired::default()));
    assert_eq!(console.state().writes, []);

    let update_type = BootImageUpdateType::Erista;
    console
        .with(update_type, |updater| {
            updater.mark_verifying_required(BootModeType::Safe)
        })
        .unwrap();
    assert_eq!(console.flags(), [0, 1]);
    let repaired = Repaired {
        normal: false,
        safe: true,
    };
    assert_eq!(console.verify_and_repair(), Ok(repaired));
    assert_eq!(console.flags(), [0, 0]);
    // The rest of the page with the flags stays as it is.
    assert!(console.bytes(BOOT0, SAVE + 2, BCT_SIZE - 2) == [0xFF; BCT_SIZE - 2]);
}

#[test]
fn every_image_counts() {
    let console = Console::new();
    let all = Repaired {
        normal: true,
        safe: true,
    };
    assert_eq!(console.verify_and_repair(), Ok(all));
    let places = [
        (BOOT0, 0, true),
        (BOOT0, 0x450, true),
        (BOOT0, 2 * BCT_SIZE + 0x3FFF, true),
        (BOOT0, 0x10_0000, true),
        (BOOT0, 0x14_0000 + 0x1_2344, true),
        (PACKAGE2[0], 0x4000, true),
        (PACKAGE2[1], 0x4000 + 0x1_FFFF, true),
        // An invalid public key can be there on purpose, and nothing reads the rest.
        (BOOT0, ERISTA_KEY, false),
        (BOOT0, 0x14_0000 + 0x1_2345, false),
        (PACKAGE2[1], 0x4000 + 0x2_0000, false),
        (BOOT1, 0, false),
    ];
    for (id, offset, is_checked) in places {
        console.set(BOOT0, SAVE, &[1, 0]);
        let byte = console.bytes(id, offset, 1)[0];
        console.set(id, offset, &[!byte]);
        let repaired = Repaired {
            normal: is_checked,
            safe: false,
        };
        assert_eq!(
            console.verify_and_repair(),
            Ok(repaired),
            "{id:?} {offset:#X}"
        );
        assert_eq!(console.flags(), [0, 0]);
    }
}

#[test]
fn a_mode_without_a_package_stays_marked() {
    let console = Console::new();
    console.state().installed.remove(0);
    let safe = Repaired {
        normal: false,
        safe: true,
    };
    assert_eq!(console.verify_and_repair(), Ok(safe));
    assert_eq!(console.flags(), [0xFF, 0]);

    // The same if the package is in the list, but not in the storage.
    console.state().packages.clear();
    console.set(BOOT0, SAVE, &[0, 1]);
    assert_eq!(console.verify_and_repair(), Ok(Repaired::default()));
    assert_eq!(console.flags(), [0, 1]);
    let result = console.update(BootImageUpdateType::Erista, BootModeType::Safe);
    assert_eq!(result, Err(updater::BOOT_IMAGE_PACKAGE_NOT_FOUND));
}

#[test]
fn one_copy_is_valid_after_an_error() {
    let update_type = BootImageUpdateType::Erista;
    let console = Console::new();
    console.verify_and_repair().unwrap();
    let old = |console: &Console| {
        let main = [
            console.bytes(BOOT0, 0, BCT_SIZE),
            console.bytes(BOOT0, 0x10_0000, PACKAGE1_SIZE),
            console.bytes(PACKAGE2[0], 0x4000, 0x2_0000),
        ];
        let sub = [
            console.bytes(BOOT0, 2 * BCT_SIZE, BCT_SIZE),
            console.bytes(BOOT0, 0x14_0000, PACKAGE1_SIZE),
            console.bytes(PACKAGE2[1], 0x4000, 0x2_0000),
        ];
        (main, sub)
    };
    let (before, _) = old(&console);

    let new = MockFileSystem::new();
    new.add("/nx/bct", pattern(0x11, 0x2000))
        .add("/nx/package1", pattern(0x12, PACKAGE1_SIZE))
        .add("/nx/package2", pattern(0x13, 0x2_0000));
    console.state().packages.insert(ID.0, new);
    console.state().writes.clear();
    let complete = Console::new();
    complete.state().packages = console.state().packages.clone();
    complete.update(update_type, BootModeType::Normal).unwrap();
    let count = complete.state().writes.len();
    let (_, after) = old(&complete);

    for limit in 0..count {
        console.state().writes.clear();
        console.state().write_limit = limit;
        let result = console.update(update_type, BootModeType::Normal);
        assert_eq!(result, Err(fs::TARGET_LOCKED));
        let (main, sub) = old(&console);
        assert!(main == before || sub == after, "after {limit} writes");
    }
}

#[test]
fn prefers_the_package_for_exfat() {
    let id = |installed: &[(u64, bool)]| {
        let console = Console::new();
        let kind = ContentMetaType::BOOT_IMAGE_PACKAGE;
        let installed = installed.iter().map(|&(id, is_exfat)| (kind, id, is_exfat));
        console.state().installed = installed.collect();
        console.with(BootImageUpdateType::Erista, |updater| {
            updater.boot_image_package_id(BootModeType::Normal)
        })
    };
    assert_eq!(id(&[]), Err(updater::BOOT_IMAGE_PACKAGE_NOT_FOUND));
    assert_eq!(id(&[(1, false)]), Ok(SystemDataId(1)));
    assert_eq!(id(&[(1, false), (2, false)]), Ok(SystemDataId(1)));
    assert_eq!(id(&[(1, false), (2, true), (3, true)]), Ok(SystemDataId(2)));
    let many: Vec<_> = (1..=0x41).map(|id| (id, id == 0x41)).collect();
    assert_eq!(id(&many), Ok(SystemDataId(1)));
}

#[test]
fn damaged_packages_give_an_error() {
    let update = |change: &dyn Fn(&MockFileSystem)| {
        let console = Console::new();
        let files = package("nx", 5);
        change(&files);
        console.state().packages.insert(ID.0, files);
        let result = console.verify_and_repair();
        let update = console.update(BootImageUpdateType::Erista, BootModeType::Normal);
        assert_eq!(update.err(), result.err());
        assert_eq!(console.flags(), [0xFF, 0xFF]);
        update
    };
    let invalid = Err(updater::INVALID_BOOT_IMAGE_PACKAGE);
    for name in ["bct", "package1", "package2"] {
        let files = MockFileSystem::new();
        let whole = package("nx", 5);
        for other in ["bct", "package1", "package2"] {
            if other != name {
                let path = format!("/nx/{other}");
                files.add(&path, whole.get(&path).unwrap());
            }
        }
        let console = Console::new();
        console.state().packages.insert(ID.0, files);
        let result = console.update(BootImageUpdateType::Erista, BootModeType::Normal);
        assert_eq!(result, invalid, "without {name}");
    }
    let version = |files: &MockFileSystem| {
        files.add("/nx/bct", vec![0xFF; BCT_SIZE]);
    };
    assert_eq!(update(&version), invalid);
    let package1 = |files: &MockFileSystem| {
        files.add("/nx/package1", vec![1; PACKAGE1_SIZE + 1]);
    };
    assert_eq!(update(&package1), invalid);
    let package2 = |files: &MockFileSystem| {
        files.add("/nx/package2", vec![1; 0x7F_C001]);
    };
    assert_eq!(update(&package2), invalid);
}
