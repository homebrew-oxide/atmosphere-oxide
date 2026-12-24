// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Compares images with those that upstream builds from the same files.

mod common;

use std::sync::Arc;

use ams_crypto::sha256;
use ams_fs::rom::{HierarchicalRomFileTable, RomFileSystemInformation};
use ams_fs::{CreateOption, File, FileSystem, MemoryStorage, OpenMode, OperationId, Path, Storage};
use ams_fs_mitm::heap::BuildHeap;
use ams_fs_mitm::romfs::LayeredRomFs;
use ams_fs_mock::MockFileSystem;
use ams_results::{Result, fs};
use common::faulty::*;
use common::*;

/// The files for a new image.
struct Sources {
    loose: Tree,
    replacement: Option<Tree>,
    original: Tree,
    replacement_image: Option<Vec<u8>>,
    original_image: Vec<u8>,
}

impl Sources {
    fn new(seed: u64, sizes: [usize; 3]) -> Self {
        let mut random = Random::new(seed);
        let [loose, replacement, original] = sizes.map(|size| random_tree(&mut random, size));
        let replacement = (sizes[1] > 0).then_some(replacement);
        Self {
            replacement_image: replacement.as_ref().map(|tree| image_of(tree, &mut random)),
            original_image: image_of(&original, &mut random),
            loose,
            replacement,
            original,
        }
    }

    fn build_on(&self, sd_card: impl FileSystem + Clone + 'static) -> Result<LayeredRomFs> {
        let storage =
            |image: &Vec<u8>| -> Box<dyn Storage> { Box::new(MemoryStorage::new(image.clone())) };
        LayeredRomFs::new(
            storage(&self.original_image),
            self.replacement_image.as_ref().map(storage),
            Some(loose_files(sd_card.clone())),
            |size| {
                let path = Path::from_static("/metadata.bin");
                sd_card.create_file(path, size, CreateOption::empty())?;
                sd_card.open_file(path, OpenMode::READ_WRITE)
            },
            &BuildHeap::default(),
        )
    }

    fn build(&self) -> LayeredRomFs {
        self.build_on(sd_card_with(&self.loose)).unwrap()
    }

    /// The contents that the new image must have.
    fn expected(&self) -> Tree {
        let mut tree = self.original.clone();
        for layer in self.replacement.iter().chain([&self.loose]) {
            for (path, contents) in layer {
                if contents.is_some() {
                    tree.insert(path.clone(), contents.clone());
                }
            }
        }
        tree
    }

    /// Writes everything that upstream's builder needs, to compare it with this one.
    fn dump(&self, name: &str, image: &[u8]) {
        let Some(directory) = std::env::var_os("ROMFS_DUMP") else {
            return;
        };
        let directory = std::path::Path::new(&directory).join(name);
        std::fs::create_dir_all(&directory).unwrap();
        let mut lines = String::new();
        let mut blob = Vec::new();
        for (path, contents) in &self.loose {
            let path: String = path.bytes().map(|byte| format!("{byte:02x}")).collect();
            match contents {
                Some(contents) => {
                    let (offset, size) = (blob.len(), contents.len());
                    lines += &format!("F {offset} {size} {path}\n");
                    blob.extend_from_slice(contents);
                }
                None => lines += &format!("D 0 0 {path}\n"),
            }
        }
        std::fs::write(directory.join("tree.txt"), lines).unwrap();
        std::fs::write(directory.join("tree.bin"), blob).unwrap();
        std::fs::write(directory.join("original.bin"), &self.original_image).unwrap();
        if let Some(image) = &self.replacement_image {
            std::fs::write(directory.join("replacement.bin"), image).unwrap();
        }
        std::fs::write(directory.join("ours.bin"), image).unwrap();
    }
}

fn read_all(image: &LayeredRomFs) -> Vec<u8> {
    let mut bytes = vec![0xCC; image.size() as usize];
    image.read(0, &mut bytes).unwrap();
    bytes
}

fn hash_of(bytes: &[u8]) -> String {
    let hash = sha256(bytes);
    hash[..8].iter().map(|byte| format!("{byte:02x}")).collect()
}

#[test]
fn images_are_the_same_as_upstream() {
    // The hashes are from the images that upstream's builder made.
    const CASES: &[(u64, [usize; 3], &str)] = &[
        (1, [0, 0, 1], "5ded3c1e6bd06079"),
        (2, [1, 0, 1], "342bd78142967ac1"),
        (3, [0, 0, 40], "095eee47839b715d"),
        (4, [40, 0, 40], "0cc93b74de877793"),
        (5, [3, 0, 300], "2ce59e00486b7224"),
        (6, [300, 0, 300], "bd9ec08d43ea9b64"),
        (7, [0, 100, 100], "bf710692bdeb4965"),
        (8, [100, 100, 100], "ee3db48834a1dcb0"),
        (9, [500, 400, 600], "cdbf8111e7f8730f"),
        (10, [30, 5, 9000], "3984a1f1190c5164"),
        (11, [900, 0, 10], "6738188493e83937"),
        (12, [200, 6000, 6000], "cef1d5fbcd2c9577"),
    ];
    let mut failures = Vec::new();
    for &(seed, sizes, expected) in CASES {
        let sources = Sources::new(seed, sizes);
        let image = read_all(&sources.build());
        sources.dump(&seed.to_string(), &image);
        let hash = hash_of(&image);
        if hash != expected {
            failures.push(format!("({seed}, {sizes:?}, \"{hash}\"),"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn every_file_is_found_with_its_contents() {
    for seed in 100..130 {
        let sources = Sources::new(seed, [60, (seed % 3) as usize * 30, 100]);
        let image = Arc::new(MemoryStorage::new(read_all(&sources.build())));
        let mut header = RomFileSystemInformation::default();
        image.read(0, bytemuck::bytes_of_mut(&mut header)).unwrap();
        let table = HierarchicalRomFileTable::from_image(image.clone(), &header).unwrap();
        for (path, contents) in sources.expected() {
            let Some(contents) = contents else {
                table.directory_id(path.as_bytes()).unwrap();
                continue;
            };
            let info = table.open_file(path.as_bytes()).unwrap();
            assert_eq!(info.size, contents.len() as i64, "{path}");
            let mut bytes = vec![0; contents.len()];
            let offset = header.body_offset + info.offset;
            image.read(offset, &mut bytes).unwrap();
            assert_eq!(bytes, contents, "{path}");
        }
    }
}

#[test]
fn parts_of_an_image_are_the_same_as_the_whole() {
    let sources = Sources::new(200, [80, 60, 100]);
    let image = sources.build();
    let whole = read_all(&image);
    let mut random = Random::new(201);
    for _ in 0..5000 {
        let offset = random.below(whole.len());
        let size = match random.below(3) {
            0 => random.below(0x20),
            1 => random.below(0x400),
            _ => random.below(0x4000),
        };
        let mut bytes = vec![0xCC; size];
        image.read(offset as i64, &mut bytes).unwrap();
        // What is after the end of the image does not change.
        let available = size.min(whole.len() - offset);
        assert_eq!(bytes[..available], whole[offset..][..available]);
        assert!(bytes[available..].iter().all(|&byte| byte == 0xCC));
    }
}

#[test]
fn reads_outside_of_the_image_fail() {
    let image = Sources::new(210, [5, 0, 5]).build();
    let mut byte = [0];
    for offset in [-1, i64::MIN, image.size(), image.size() + 1, i64::MAX] {
        assert_eq!(image.read(offset, &mut byte), Err(fs::INVALID_OFFSET));
        assert_eq!(image.read(offset, &mut []), Ok(()));
    }
}

#[test]
fn a_failure_at_any_step_stops_the_build() {
    let sources = Sources::new(220, [12, 5, 12]);
    let expected = read_all(&sources.build());
    for step in 0.. {
        let fault = Fault::at(step);
        let sd_card = Arc::new(Faulty(sd_card_with(&sources.loose), fault.clone()));
        let result = sources.build_on(sd_card);
        match step {
            // Without the folder on the SD card, the first thing that fails is the new file.
            0 => assert_eq!(result.map(|_| ()), Err(FAULT)),
            _ if fault.has_happened() => {
                if let Ok(image) = result {
                    // The last operation of the build was the one before.
                    let mut bytes = vec![0; expected.len()];
                    assert_eq!(image.read(0, &mut bytes), Err(FAULT));
                    return;
                }
                assert_eq!(result.map(|_| ()), Err(FAULT));
            }
            _ => unreachable!("the build has more steps"),
        }
    }
}

#[test]
fn a_folder_that_does_not_open_counts_as_empty() {
    let sources = Sources::new(230, [10, 0, 10]);
    let image = LayeredRomFs::new(
        Box::new(MemoryStorage::new(sources.original_image.clone())),
        None,
        Some(loose_files(Faulty(
            sd_card_with(&sources.loose),
            Fault::at(0),
        ))),
        create_metadata,
        &BuildHeap::default(),
    )
    .unwrap();

    let without_files = Sources {
        loose: Tree::new(),
        ..Sources::new(230, [10, 0, 10])
    };
    assert_eq!(read_all(&image), read_all(&without_files.build()));
}

#[test]
fn an_image_that_cannot_be_read_stops_the_build() {
    let sources = Sources::new(240, [2, 0, 30]);
    for step in 0..10 {
        let original = MemoryStorage::new(sources.original_image.clone());
        let fault = Fault::at(step);
        let result = LayeredRomFs::new(
            Box::new(Faulty(original, fault.clone())),
            None,
            None,
            create_metadata,
            &BuildHeap::default(),
        );
        assert_eq!(result.is_err(), fault.has_happened() && step < 3, "{step}");
    }
}

fn create_metadata(size: i64) -> Result<Box<dyn File>> {
    MockFileSystem::new()
        .add("/metadata.bin", vec![0; size as usize])
        .open_file(Path::from_static("/metadata.bin"), OpenMode::READ_WRITE)
}

/// An image where the keys for everything after an offset are missing.
struct MissingKey(MemoryStorage<Vec<u8>>, i64);

impl Storage for MissingKey {
    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        if offset + buffer.len() as i64 > self.1 {
            return Err(fs::NCA_EXTERNAL_KEY_NOT_FOUND);
        }
        self.0.read(offset, buffer)
    }

    fn write(&self, _offset: i64, _buffer: &[u8]) -> Result {
        unreachable!()
    }

    fn flush(&self) -> Result {
        unreachable!()
    }

    fn set_size(&self, _size: i64) -> Result {
        unreachable!()
    }

    fn size(&self) -> Result<i64> {
        self.0.size()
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

#[test]
fn an_image_without_keys_has_no_files() {
    let sources = Sources::new(250, [10, 0, 10]);
    let sd_card = sd_card_with(&sources.loose);
    let image = LayeredRomFs::new(
        Box::new(MissingKey(
            MemoryStorage::new(sources.original_image.clone()),
            0x50,
        )),
        None,
        Some(loose_files(sd_card)),
        create_metadata,
        &BuildHeap::default(),
    )
    .unwrap();

    let only_loose = Sources {
        original_image: image_of(&Tree::new(), &mut Random::new(0)),
        ..Sources::new(250, [10, 0, 10])
    };
    assert_eq!(
        hash_of(&read_all(&image)),
        hash_of(&read_all(&only_loose.build()))
    );
}

#[test]
fn files_that_change_after_the_build_are_errors() {
    let tree = Tree::from([
        ("/a".into(), Some(vec![1; 0x100])),
        ("/b".into(), Some(vec![2; 0x100])),
    ]);
    let sources = Sources {
        loose: tree,
        ..Sources::new(260, [0, 0, 1])
    };
    let sd_card = sd_card_with(&sources.loose);
    let image = sources.build_on(sd_card.clone()).unwrap();
    let mut bytes = [0; 0x100];

    let path = Path::from_static("/romfs/a");
    sd_card
        .open_file(path, OpenMode::WRITE)
        .unwrap()
        .set_size(0x80)
        .unwrap();
    assert_eq!(image.read(0x200, &mut bytes[..0x80]), Ok(()));
    assert!(image.read(0x200, &mut bytes[..0x81]).is_err());

    sd_card.delete_file(path).unwrap();
    assert_eq!(image.read(0x200, &mut bytes), Err(fs::PATH_NOT_FOUND));
    assert_eq!(image.read(0x300, &mut bytes), Ok(()));
    assert_eq!(bytes, [2; 0x100]);
}

#[test]
fn damaged_images_never_panic() {
    let sources = Sources::new(270, [3, 0, 40]);
    let image = &sources.original_image;
    let mut header = RomFileSystemInformation::default();
    bytemuck::bytes_of_mut(&mut header).copy_from_slice(&image[..0x50]);
    let tables = header.directory_bucket_offset as usize;

    let mut random = Random::new(271);
    let mut errors = 0;
    for _ in 0..3000 {
        let mut damaged = image.clone();
        for _ in 0..=random.below(3) {
            let position = match random.below(4) {
                0 => random.below(0x50),
                _ => tables + random.below(image.len() - tables),
            };
            damaged[position] = random.next() as u8;
        }
        let result = LayeredRomFs::new(
            Box::new(MemoryStorage::new(damaged)),
            None,
            Some(loose_files(sd_card_with(&sources.loose))),
            create_metadata,
            &BuildHeap::default(),
        );
        match result {
            Ok(image) if image.size() < 0x10_0000 => {
                let mut bytes = vec![0; image.size() as usize];
                // A file can be outside of the damaged image.
                let _ = image.read(0, &mut bytes);
            }
            Ok(_) => {}
            Err(_) => errors += 1,
        }
    }
    assert!(errors > 0);
}
