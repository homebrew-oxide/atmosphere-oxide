// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Damaged file systems give errors, but no panics and no endless loops.

mod support;

use ams_fat::{Buffers, Error, Extent, Format, OpenFlags, Result, Volume};
use support::{Disk, DiskError, Random, format, u16_at, u32_at};

const RW: OpenFlags = OpenFlags::READ.union(OpenFlags::WRITE);
const FORMATS: [(Format, u32); 4] = [
    (Format::Fat12, 300),
    (Format::Fat16, 4085),
    (Format::Fat32, 65525),
    (Format::ExFat, 500),
];

/// Where the parts of an image are, in bytes.
struct Places {
    fat: usize,
    heap: usize,
    root: usize,
}

impl Places {
    fn new(data: &[u8], kind: Format) -> Self {
        if kind == Format::ExFat {
            let heap = u32_at(data, 88) as usize * 512;
            return Self {
                fat: u32_at(data, 80) as usize * 512,
                heap,
                root: heap + (u32_at(data, 96) as usize - 2) * 512,
            };
        }
        let fat = u16_at(data, 14) as usize * 512;
        let size = u16_at(data, 22).max(u32_at(data, 36) * u32::from(kind == Format::Fat32));
        let root = fat + 2 * size as usize * 512;
        Self {
            fat,
            heap: root + u16_at(data, 17) as usize * 32,
            root,
        }
    }

    fn set_link(&self, data: &mut [u8], kind: Format, cluster: u32, value: u32) {
        let index = cluster as usize;
        match kind {
            Format::Fat12 => {
                let offset = self.fat + index * 3 / 2;
                let shift = index % 2 * 4;
                let old = u16_at(data, offset) & !(0xFFF << shift);
                let new = (old | value << shift) as u16;
                data[offset..offset + 2].copy_from_slice(&new.to_le_bytes());
            }
            Format::Fat16 => {
                let offset = self.fat + index * 2;
                data[offset..offset + 2].copy_from_slice(&(value as u16).to_le_bytes());
            }
            _ => {
                let offset = self.fat + index * 4;
                data[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
            }
        }
    }
}

/// Creates two fragmented files in the root and some directories.
fn populate(kind: Format, clusters: u32) -> Vec<u8> {
    let mut disk = Disk::new(format(kind, clusters, 1));
    let mut buffers = Buffers::new();
    let mut volume = Volume::mount(&mut disk, &mut buffers).unwrap();
    let mut one = volume.open("one", RW | OpenFlags::CREATE_NEW).unwrap();
    let mut two = volume.open("two", RW | OpenFlags::CREATE_NEW).unwrap();
    for _ in 0..6 {
        volume.write(&mut one, &[1; 512]).unwrap();
        volume.write(&mut two, &[2; 1024]).unwrap();
    }
    volume.close(one).unwrap();
    volume.close(two).unwrap();
    volume.create_dir("dir").unwrap();
    volume
        .create_dir("dir/A directory with a long name")
        .unwrap();
    for index in 0..20 {
        let path = format!("dir/A file with number {index}");
        let mut file = volume.open(&path, RW | OpenFlags::CREATE_NEW).unwrap();
        volume.write(&mut file, &[index; 100]).unwrap();
        volume.close(file).unwrap();
    }
    volume.unmount().unwrap();
    disk.data
}

fn find_entry(data: &[u8], root: usize, kind: Format, name: &str) -> usize {
    let is_match = |entry: &[u8]| {
        if kind == Format::ExFat {
            let units: Vec<u8> = name.bytes().flat_map(|byte| [byte, 0]).collect();
            entry[0] == 0x85
                && data[root..].len() > 96
                && entry[64..].starts_with(&[0xC1])
                && entry[66..].starts_with(&units)
        } else {
            entry.starts_with(name.to_uppercase().as_bytes()) && entry[11] != 0x0F
        }
    };
    (root..root + 512)
        .step_by(32)
        .find(|&offset| is_match(&data[offset..]))
        .unwrap()
}

fn first_cluster(data: &[u8], entry: usize, kind: Format) -> u32 {
    if kind == Format::ExFat {
        u32_at(data, entry + 32 + 20)
    } else {
        u16_at(data, entry + 26)
    }
}

/// Repairs the checksum after a change of an entry on exFAT.
fn update_checksum(data: &mut [u8], entry: usize) {
    let size = (usize::from(data[entry + 1]) + 1) * 32;
    let checksum = data[entry..entry + size]
        .iter()
        .enumerate()
        .filter(|(index, _)| *index != 2 && *index != 3)
        .fold(0u16, |sum, (_, byte)| {
            sum.rotate_right(1).wrapping_add((*byte).into())
        });
    data[entry + 2..entry + 4].copy_from_slice(&checksum.to_le_bytes());
}

/// Uses everything in the volume. The limit of accesses is far above what this
/// needs.
fn use_everything(data: Vec<u8>) -> Result<(), DiskError> {
    let mut disk = Disk::new(data);
    disk.accesses_left = 3_000_000;
    let result = (|| {
        let mut buffers = Buffers::new();
        let mut volume = Volume::mount(&mut disk, &mut buffers)?;
        let mut results = vec![];
        for path in ["", "dir", "dir/A directory with a long name"] {
            results.push((|| {
                let mut dir = volume.open_dir(path)?;
                while volume.read_dir(&mut dir)?.is_some() {}
                Ok(())
            })());
        }
        for path in ["one", "two", "dir/A file with number 7", "dir/new"] {
            results.push((|| {
                let mut file = volume.open(path, RW | OpenFlags::OPEN_ALWAYS)?;
                let mut buffer = [0; 700];
                let mut rest = 100_000;
                while rest > 0 && volume.read(&mut file, &mut buffer)? != 0 {
                    rest -= 700;
                }
                volume.extents(&file, &mut [Extent::default(); 8])?;
                volume.write(&mut file, &[9; 3000])?;
                volume.set_len(&mut file, 600)?;
                volume.close(file)
            })());
        }
        results.push(volume.rename("two", "dir/another long name"));
        results.push(volume.create_dir("dir/x"));
        results.push(volume.remove("one"));
        results.push(volume.remove("dir/A directory with a long name"));
        results.push(volume.free_space().map(drop));
        results.push(volume.flush());
        for result in &results {
            assert_ne!(*result, Err(Error::Device(DiskError::TooManyAccesses)));
        }
        results.into_iter().collect()
    })();
    assert_ne!(result, Err(Error::Device(DiskError::TooManyAccesses)));
    result
}

#[test]
fn the_intact_image_works() {
    for (kind, clusters) in FORMATS {
        assert_eq!(use_everything(populate(kind, clusters)), Ok(()), "{kind:?}");
    }
}

fn read_file(data: Vec<u8>, path: &str) -> Result<usize, DiskError> {
    let mut disk = Disk::new(data);
    disk.accesses_left = 100_000;
    let mut buffers = Buffers::new();
    let mut volume = Volume::mount(&mut disk, &mut buffers)?;
    let mut file = volume.open(path, OpenFlags::READ)?;
    let mut size = 0;
    loop {
        match volume.read(&mut file, &mut [0; 512])? {
            0 => return Ok(size),
            count => size += count,
        }
    }
}

#[test]
fn loops_of_clusters_are_errors() {
    for (kind, clusters) in FORMATS {
        let mut data = populate(kind, clusters);
        let places = Places::new(&data, kind);
        let entry = find_entry(&data, places.root, kind, "one");
        let first = first_cluster(&data, entry, kind);
        // The second cluster of the file comes after two of the other one.
        for target in [first, first + 3] {
            places.set_link(&mut data, kind, first + 3, target);
            assert_eq!(
                read_file(data.clone(), "one"),
                Err(Error::Corrupted),
                "{kind:?}"
            );
            assert!(use_everything(data.clone()).is_err());
        }

        let mut data = populate(kind, clusters);
        let entry = find_entry(&data, places.root, kind, "dir");
        let first = first_cluster(&data, entry, kind);
        if kind == Format::ExFat {
            data[entry + 32 + 1] &= !2;
            update_checksum(&mut data, entry);
        }
        places.set_link(&mut data, kind, first, first);
        let mut disk = Disk::new(data);
        disk.accesses_left = 100_000;
        let mut buffers = Buffers::new();
        let mut volume = Volume::mount(&mut disk, &mut buffers).unwrap();
        let error = volume.metadata("dir/does not exist").unwrap_err();
        assert_eq!(error, Error::Corrupted, "{kind:?}");
        let error = volume.create_dir("dir/does not exist").unwrap_err();
        assert_eq!(error, Error::Corrupted, "{kind:?}");
    }
}

#[test]
fn wrong_links_are_errors() {
    for (kind, clusters) in FORMATS {
        let data = populate(kind, clusters);
        let places = Places::new(&data, kind);
        let entry = find_entry(&data, places.root, kind, "one");
        let first = first_cluster(&data, entry, kind);
        let bad = match kind {
            Format::Fat12 => 0xFF7,
            Format::Fat16 => 0xFFF7,
            Format::Fat32 => 0x0FFF_FFF7,
            Format::ExFat => 0xFFFF_FFF7,
        };
        for target in [0, 1, clusters + 2, bad] {
            let mut data = data.clone();
            places.set_link(&mut data, kind, first, target);
            assert_eq!(
                read_file(data, "one"),
                Err(Error::Corrupted),
                "{kind:?} {target:#x}"
            );
        }
    }
}

#[test]
fn wrong_sizes_are_errors() {
    for (kind, clusters) in FORMATS {
        let data = populate(kind, clusters);
        let places = Places::new(&data, kind);
        let entry = find_entry(&data, places.root, kind, "one");
        // One cluster more than there is, and more than the volume has.
        for len in [6 * 512 + 1, clusters * 512 + 1, u32::MAX] {
            let mut data = data.clone();
            if kind == Format::ExFat {
                data[entry + 32 + 8..][..4].copy_from_slice(&len.to_le_bytes());
                data[entry + 32 + 24..][..4].copy_from_slice(&len.to_le_bytes());
                update_checksum(&mut data, entry);
            } else {
                data[entry + 28..][..4].copy_from_slice(&len.to_le_bytes());
            }
            assert_eq!(
                read_file(data, "one"),
                Err(Error::Corrupted),
                "{kind:?} {len}"
            );
        }
    }
}

#[test]
fn wrong_first_clusters_are_errors() {
    for (kind, clusters) in FORMATS {
        let data = populate(kind, clusters);
        let places = Places::new(&data, kind);
        for name in ["one", "dir"] {
            let entry = find_entry(&data, places.root, kind, name);
            for first in [0u32, 1, clusters + 2, 0xFFFF] {
                let mut data = data.clone();
                if kind == Format::ExFat {
                    data[entry + 52..][..4].copy_from_slice(&first.to_le_bytes());
                    update_checksum(&mut data, entry);
                } else {
                    data[entry + 26..][..2].copy_from_slice(&first.to_le_bytes()[..2]);
                    data[entry + 20] = u8::from(kind == Format::Fat32 && first > 2);
                }
                let mut disk = Disk::new(data);
                let mut buffers = Buffers::new();
                let mut volume = Volume::mount(&mut disk, &mut buffers).unwrap();
                let error = if name == "one" {
                    volume.open(name, OpenFlags::READ).map(drop)
                } else {
                    volume.open_dir(name).map(drop)
                };
                assert_eq!(error, Err(Error::Corrupted), "{kind:?} {name} {first:#x}");
            }
        }
    }
}

#[test]
fn incomplete_entries_of_exfat_are_errors() {
    let (kind, clusters) = (Format::ExFat, 500);
    let data = populate(kind, clusters);
    let places = Places::new(&data, kind);
    let entry = find_entry(&data, places.root, kind, "one");
    let check = |change: &dyn Fn(&mut [u8]), repair: bool| {
        let mut data = data.clone();
        change(&mut data[entry..]);
        if repair {
            update_checksum(&mut data, entry);
        }
        read_file(data, "one")
    };
    assert_eq!(check(&|_| {}, true), Ok(6 * 512));
    // The checksum is wrong.
    assert_eq!(check(&|set| set[4] ^= 1, false), Err(Error::Corrupted));
    // Too few and too many entries, and one that has another type.
    assert_eq!(check(&|set| set[1] = 1, false), Err(Error::Corrupted));
    assert_eq!(check(&|set| set[1] = 200, false), Err(Error::Corrupted));
    assert_eq!(check(&|set| set[1] = 255, false), Err(Error::Corrupted));
    assert_eq!(check(&|set| set[32] = 0xC1, true), Err(Error::Corrupted));
    assert_eq!(check(&|set| set[64] = 0xC0, true), Err(Error::Corrupted));
    // The name is longer than its entries, or empty.
    assert_eq!(check(&|set| set[32 + 3] = 16, true), Err(Error::Corrupted));
    assert_eq!(check(&|set| set[32 + 3] = 0, true), Err(Error::Corrupted));
    // More data is valid than there is.
    assert_eq!(check(&|set| set[32 + 10] = 1, true), Err(Error::Corrupted));

    // A directory that is cut off in the middle of a set.
    let dir = find_entry(&data, places.root, kind, "dir");
    let mut data = data.clone();
    data[dir + 32 + 24..][..8].copy_from_slice(&(512u64 - 32).to_le_bytes());
    update_checksum(&mut data, dir);
    let mut disk = Disk::new(data);
    let mut buffers = Buffers::new();
    let mut volume = Volume::mount(&mut disk, &mut buffers).unwrap();
    let mut dir = volume.open_dir("dir").unwrap();
    let error = loop {
        match volume.read_dir(&mut dir) {
            Ok(Some(_)) => {}
            other => break other,
        }
    };
    assert_eq!(error, Err(Error::Corrupted));
}

#[test]
fn orphaned_long_names_are_ignored() {
    let (kind, clusters) = (Format::Fat16, 4085);
    let mut data = populate(kind, clusters);
    let places = Places::new(&data, kind);
    let dir = find_entry(&data, places.root, kind, "dir");
    let start = places.heap + (first_cluster(&data, dir, kind) as usize - 2) * 512;
    // Dot entries, three parts of a long name, and the short one.
    assert_eq!(data[start + 64], 0x43);
    data[start + 96] = 0x01;
    let mut disk = Disk::new(data);
    let mut buffers = Buffers::new();
    let mut volume = Volume::mount(&mut disk, &mut buffers).unwrap();
    let mut dir = volume.open_dir("dir").unwrap();
    let entry = volume.read_dir(&mut dir).unwrap().unwrap();
    assert_eq!(entry.name.to_string(), "ADIREC~1");
    assert!(volume.metadata("dir/adirec~1").unwrap().is_dir());
}

#[test]
fn boot_sectors_are_checked() {
    let mount = |data: Vec<u8>| {
        let mut disk = Disk::new(data);
        let mut buffers = Buffers::new();
        Volume::mount(&mut disk, &mut buffers).map(drop)
    };
    assert_eq!(mount(vec![0; 4096]), Err(Error::NoFileSystem));
    assert_eq!(mount(vec![]), Err(Error::Device(DiskError::OutOfRange)));
    for (kind, clusters) in FORMATS {
        let data = format(kind, clusters, 1);
        assert_eq!(mount(data.clone()), Ok(()));
        let changes: &[(usize, &[u8])] = if kind == Format::ExFat {
            &[
                (72, &[1, 0, 0, 0]), // size of the volume
                (80, &[0xFF; 4]),    // start of the table
                (84, &[1, 0, 0, 0]), // size of the table
                (88, &[0xFF; 4]),    // start of the clusters
                (92, &[0xFF; 4]),    // number of clusters
                (92, &[0; 4]),
                (96, &[1, 0, 0, 0]), // root directory
                (105, &[2]),         // version
                (108, &[12]),        // sector size
                (109, &[17]),        // cluster size
                (110, &[2]),         // number of tables
                (510, &[0, 0]),
            ]
        } else {
            &[
                (0, &[0]),
                (11, &[0, 8]), // sector size
                (13, &[0]),    // cluster size
                (13, &[3]),
                (14, &[0, 0]), // reserved sectors
                (16, &[0]),    // number of tables
                (16, &[9]),
                (17, &[1, 0]),       // entries of the root directory
                (32, &[7, 0, 0, 0]), // size of the volume
                (32, &[0xFF; 4]),
                (510, &[0, 0]),
            ]
        };
        for (offset, bytes) in changes {
            let mut data = data.clone();
            data[*offset..offset + bytes.len()].copy_from_slice(bytes);
            assert_eq!(
                mount(data),
                Err(Error::NoFileSystem),
                "{kind:?} {offset} {bytes:?}"
            );
        }
    }
}

#[test]
fn random_damage_is_survived() {
    let mut random = Random(0x1234_5678_9ABC_DEF1);
    for (kind, clusters) in FORMATS {
        let intact = populate(kind, clusters);
        let places = Places::new(&intact, kind);
        let mut errors = 0;
        let rounds = if kind == Format::Fat32 { 60 } else { 400 };
        for round in 0..rounds {
            let mut data = intact.clone();
            for _ in 0..1 + random.below(8) {
                let offset = match round % 4 {
                    // Boot sectors, the used part of the table, the root
                    // directory, and the clusters of the other directories.
                    0 => random.below(512),
                    1 => places.fat + random.below(200),
                    2 => places.root + random.below(512),
                    _ => places.heap + random.below(70 * 512),
                };
                data[offset] = random.next() as u8;
            }
            errors += u32::from(use_everything(data).is_err());
        }
        assert!(errors > rounds / 10, "{kind:?} {errors}");
    }
}
