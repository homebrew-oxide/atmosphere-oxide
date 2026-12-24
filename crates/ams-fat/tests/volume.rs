// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use std::collections::BTreeMap;

use ams_fat::{Attributes, Buffers, Error, Extent, Format, OpenFlags, Timestamp, Volume};
use ams_fat_mock::{Checker, Disk, DiskError, Random, format, with_partition};

const FORMATS: [(Format, u32, u32); 6] = [
    (Format::Fat12, 400, 1),
    (Format::Fat12, 4084, 2),
    (Format::Fat16, 4085, 1),
    (Format::Fat32, 65525, 1),
    (Format::ExFat, 600, 1),
    (Format::ExFat, 5000, 8),
];

const RW: OpenFlags = OpenFlags::READ.union(OpenFlags::WRITE);

/// Runs a test on every format, checks the result and mounts it again.
fn on_all(test: impl Fn(&mut Volume<'_, &mut Disk>)) {
    for (kind, clusters, sectors) in FORMATS {
        let mut disk = Disk::new(format(kind, clusters, sectors));
        let mut buffers = Buffers::new();
        let mut volume = Volume::mount(&mut disk, &mut buffers).unwrap();
        assert_eq!(volume.format(), kind);
        test(&mut volume);
        volume.unmount().unwrap();
        Checker::check(&disk.data, kind);
    }
}

fn write(volume: &mut Volume<'_, &mut Disk>, path: &str, data: &[u8]) {
    let mut file = volume
        .open(path, OpenFlags::WRITE | OpenFlags::CREATE_ALWAYS)
        .unwrap();
    volume.write(&mut file, data).unwrap();
    volume.close(file).unwrap();
}

fn read(volume: &mut Volume<'_, &mut Disk>, path: &str) -> Vec<u8> {
    let mut file = volume.open(path, OpenFlags::READ).unwrap();
    let mut data = vec![0xEE; file.len() as usize + 10];
    let size = volume.read(&mut file, &mut data).unwrap();
    assert_eq!(size as u64, file.len());
    assert!(file.is_at_end());
    data.truncate(size);
    data
}

fn list(volume: &mut Volume<'_, &mut Disk>, path: &str) -> Vec<String> {
    let mut dir = volume.open_dir(path).unwrap();
    let mut names = vec![];
    while let Some(entry) = volume.read_dir(&mut dir).unwrap() {
        names.push(entry.name.to_string());
    }
    assert_eq!(volume.read_dir(&mut dir).unwrap(), None);
    names
}

fn pattern(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|index| (index / 512 * 7 + index) as u8 ^ seed)
        .collect()
}

#[test]
fn files_keep_their_content() {
    on_all(|volume| {
        for (index, len) in [0, 1, 511, 512, 513, 4096, 5000, 40_000]
            .into_iter()
            .enumerate()
        {
            let path = format!("/file with a long name {index}.bin");
            write(volume, &path, &pattern(len, index as u8));
            assert_eq!(read(volume, &path), pattern(len, index as u8));
            assert_eq!(volume.metadata(&path).unwrap().len, len as u64);
        }
        assert_eq!(list(volume, "/").len(), 8);
        write(volume, "/file with a long name 7.bin", b"short");
        assert_eq!(read(volume, "FILE WITH A LONG NAME 7.BIN"), b"short");
    });
}

#[test]
fn names_do_not_depend_on_case() {
    on_all(|volume| {
        volume.create_dir("Atmosphere").unwrap();
        volume.create_dir("/atmosphere\\Contents/").unwrap();
        write(volume, "/ATMOSPHERE/contents/B\u{e4}r \u{1f600}.txt", b"x");
        assert_eq!(
            read(volume, "/atmosphere/CONTENTS/b\u{c4}R \u{1f600}.TXT"),
            b"x"
        );
        assert_eq!(
            list(volume, "atmosphere/contents"),
            ["B\u{e4}r \u{1f600}.txt"]
        );
        assert_eq!(list(volume, ""), ["Atmosphere"]);
        let dir = volume.metadata("\\/atmosphere//contents\\\\").unwrap();
        assert!(dir.is_dir());
        for flags in [OpenFlags::CREATE_NEW, OpenFlags::CREATE_NEW | RW] {
            let error = volume.open("atmosphere/contents/b\u{c4}r \u{1f600}.txt", flags);
            assert_eq!(error.unwrap_err(), Error::AlreadyExists);
        }
        let is_exfat = volume.format() == Format::ExFat;
        write(volume, "\u{131}", b"dotless");
        let result = volume.metadata("I");
        // The table on the exFAT image does not map this letter.
        assert_eq!(result.is_err(), is_exfat);
    });
}

#[test]
fn the_longest_names_work() {
    on_all(|volume| {
        volume.create_dir("dir").unwrap();
        let names = ["x".repeat(255), "x".repeat(254) + "y", "\u{e4}".repeat(255)];
        for (name, content) in names.iter().zip([b"1", b"2", b"3"]) {
            write(volume, &format!("dir/{name}"), content);
        }
        for (name, content) in names.iter().zip([b"1", b"2", b"3"]) {
            let path = format!("DIR/{}", name.to_uppercase());
            assert_eq!(read(volume, &path), content);
        }
        assert_eq!(list(volume, "dir"), names);

        let too_long = "x".repeat(256);
        let error = volume.open(&too_long, OpenFlags::CREATE_NEW | RW);
        assert_eq!(error.unwrap_err(), Error::InvalidName);
    });
}

#[test]
fn errors_name_the_reason() {
    on_all(|volume| {
        volume.create_dir("dir").unwrap();
        write(volume, "file", b"1");
        write(volume, "dir/file", b"2");
        let read = OpenFlags::READ;
        assert_eq!(volume.open("none", read).unwrap_err(), Error::FileNotFound);
        assert_eq!(
            volume.open("none/x", read).unwrap_err(),
            Error::PathNotFound
        );
        assert_eq!(
            volume.open("file/x", read).unwrap_err(),
            Error::NotDirectory
        );
        assert_eq!(volume.open("dir", read).unwrap_err(), Error::IsDirectory);
        assert_eq!(volume.open("/", read).unwrap_err(), Error::InvalidName);
        assert_eq!(volume.open("a?b", RW).unwrap_err(), Error::InvalidName);
        assert_eq!(volume.open_dir("file").unwrap_err(), Error::NotDirectory);
        assert_eq!(volume.create_dir("DIR"), Err(Error::AlreadyExists));
        assert_eq!(volume.create_dir("file"), Err(Error::AlreadyExists));
        assert_eq!(volume.create_dir("x/y"), Err(Error::PathNotFound));
        assert_eq!(volume.remove("dir"), Err(Error::DirectoryNotEmpty));
        assert_eq!(volume.rename("dir", "file"), Err(Error::AlreadyExists));
        assert_eq!(volume.rename("dir", "dir/sub"), Err(Error::InvalidName));
        assert_eq!(volume.rename("none", "x"), Err(Error::FileNotFound));

        let mut file = volume.open("file", read).unwrap();
        assert_eq!(volume.write(&mut file, b"x"), Err(Error::AccessDenied));
        assert_eq!(volume.set_len(&mut file, 0), Err(Error::AccessDenied));
        let mut file = volume.open("file", OpenFlags::WRITE).unwrap();
        assert_eq!(volume.read(&mut file, &mut [0]), Err(Error::AccessDenied));
        file.seek(u64::MAX);
        assert_eq!(volume.write(&mut file, b"xx"), Err(Error::FileTooLarge));
        let expected = if volume.format() == Format::ExFat {
            Error::NoSpace
        } else {
            Error::FileTooLarge
        };
        assert_eq!(volume.set_len(&mut file, 1 << 32), Err(expected));
    });
}

#[test]
fn directories_can_be_removed_and_moved() {
    on_all(|volume| {
        volume.create_dir("a").unwrap();
        volume.create_dir("a/b").unwrap();
        volume.create_dir("c").unwrap();
        write(volume, "a/b/file", &pattern(3000, 1));
        volume
            .rename("a/b", "c/A much longer name than before")
            .unwrap();
        assert_eq!(
            read(volume, "c/a MUCH longer name than before/file"),
            pattern(3000, 1)
        );
        assert!(list(volume, "a").is_empty());
        volume
            .rename("c/a much longer name than before", "b")
            .unwrap();
        volume.rename("b/file", "FILE").unwrap();
        volume.rename("file", "File").unwrap();
        let mut names = list(volume, "/");
        names.sort();
        assert_eq!(names, ["File", "a", "b", "c"]);
        volume.remove("b").unwrap();
        volume.remove("a").unwrap();
        volume.remove("c").unwrap();
        volume.remove("fILE").unwrap();
        assert!(list(volume, "/").is_empty());
    });
}

#[test]
fn directories_grow() {
    on_all(|volume| {
        volume.create_dir("many").unwrap();
        // Another file after the directory makes it fragmented.
        write(volume, "blocker", b"x");
        for index in 0..100 {
            write(
                volume,
                &format!("many/A file with number {index:03}"),
                &[index],
            );
            if index == 50 {
                write(volume, "second blocker", b"y");
            }
        }
        for index in 0..100 {
            assert_eq!(
                read(volume, &format!("many/a FILE with number {index:03}")),
                [index]
            );
        }
        assert_eq!(list(volume, "many").len(), 100);
        for index in (0..100).step_by(3) {
            volume
                .remove(&format!("many/a file with number {index:03}"))
                .unwrap();
        }
        assert_eq!(list(volume, "many").len(), 66);
    });
}

#[test]
fn a_fixed_root_directory_gets_full() {
    let mut disk = Disk::new(format(Format::Fat16, 4085, 1));
    let mut buffers = Buffers::new();
    let mut volume = Volume::mount(&mut disk, &mut buffers).unwrap();
    for index in 0..64 {
        write(&mut volume, &format!("{index}"), b"x");
    }
    let error = volume.open("one", RW | OpenFlags::CREATE_NEW).unwrap_err();
    assert_eq!(error, Error::DirectoryFull);
    assert_eq!(volume.create_dir("two"), Err(Error::DirectoryFull));
    volume.remove("5").unwrap();
    volume.create_dir("two").unwrap();
    volume.unmount().unwrap();
    assert_eq!(Checker::check(&disk.data, Format::Fat16), 64);
}

#[test]
fn a_full_volume_keeps_what_fits() {
    on_all(|volume| {
        volume.create_dir("dir").unwrap();
        let free = volume.free_space().unwrap();
        let mut file = volume.open("big", RW | OpenFlags::CREATE_NEW).unwrap();
        volume
            .write(&mut file, &pattern(free as usize - 512, 3))
            .unwrap();
        let result = volume.write(&mut file, &[1; 20_000]);
        assert_eq!(result, Err(Error::NoSpace), "{volume:?} {}", file.len());
        assert_eq!(file.len(), file.position());
        assert!(file.len() <= volume.total_space());
        volume.close(file).unwrap();
        assert_eq!(volume.create_dir("no"), Err(Error::NoSpace));
        volume.remove("big").unwrap();
        assert_eq!(volume.free_space().unwrap(), free);
        assert_eq!(list(volume, "/"), ["dir"]);
    });
}

#[test]
fn space_is_counted() {
    on_all(|volume| {
        let cluster = u64::from(volume.cluster_size());
        let before = volume.free_space().unwrap();
        write(volume, "x", &vec![1; cluster as usize * 3 + 1]);
        assert_eq!(volume.free_space().unwrap(), before - 4 * cluster);
        let mut file = volume.open("x", RW).unwrap();
        volume.set_len(&mut file, cluster).unwrap();
        volume.close(file).unwrap();
        assert_eq!(volume.free_space().unwrap(), before - cluster);
        assert!(before < volume.total_space() || volume.format() != Format::ExFat);
    });
}

#[test]
fn size_changes_never_show_old_data() {
    on_all(|volume| {
        write(volume, "old", &vec![0xAA; 50_000]);
        volume.remove("old").unwrap();

        let mut file = volume.open("new", RW | OpenFlags::CREATE_NEW).unwrap();
        volume.write(&mut file, b"start").unwrap();
        file.seek(3000);
        volume.write(&mut file, b"end").unwrap();
        volume.set_len(&mut file, 9000).unwrap();
        assert_eq!(file.position(), 3003);
        volume.close(file).unwrap();

        let mut expected = vec![0; 9000];
        expected[..5].copy_from_slice(b"start");
        expected[3000..3003].copy_from_slice(b"end");
        assert_eq!(read(volume, "new"), expected);

        let mut file = volume.open("new", RW).unwrap();
        volume.set_len(&mut file, 2).unwrap();
        volume.set_len(&mut file, 600).unwrap();
        file.seek(700);
        volume.write(&mut file, b"x").unwrap();
        volume.close(file).unwrap();
        let mut expected = vec![0; 701];
        expected[..2].copy_from_slice(b"st");
        expected[700] = b'x';
        assert_eq!(read(volume, "new"), expected);
    });
}

#[test]
fn append_starts_at_the_end() {
    on_all(|volume| {
        let mut expected = vec![];
        for index in 0..30 {
            let mut file = volume
                .open("log", OpenFlags::WRITE | OpenFlags::APPEND)
                .unwrap();
            let line = format!("line {index} {}\n", "x".repeat(index * 5));
            volume.write(&mut file, line.as_bytes()).unwrap();
            volume.close(file).unwrap();
            expected.extend_from_slice(line.as_bytes());
        }
        assert_eq!(read(volume, "log"), expected);
    });
}

#[test]
fn several_files_can_be_open() {
    on_all(|volume| {
        let mut files: Vec<_> = (0..5)
            .map(|index| {
                volume
                    .open(&format!("f{index}"), RW | OpenFlags::CREATE_NEW)
                    .unwrap()
            })
            .collect();
        for round in 0..40 {
            for (index, file) in files.iter_mut().enumerate() {
                volume
                    .write(file, &[(round * 5 + index) as u8; 100])
                    .unwrap();
            }
        }
        for (index, file) in files.iter_mut().enumerate() {
            file.seek(0);
            let mut data = [0; 4000];
            assert!(volume.read_exact(file, &mut data).unwrap());
            for (round, part) in data.chunks(100).enumerate() {
                assert!(
                    part.iter()
                        .all(|&byte| usize::from(byte) == (round * 5 + index) & 0xFF)
                );
            }
        }
        for file in files {
            volume.close(file).unwrap();
        }
    });
}

#[test]
fn large_transfers_do_not_go_through_the_buffer() {
    for (kind, clusters, sectors) in FORMATS {
        let mut disk = Disk::new(format(kind, clusters, sectors));
        let mut buffers = Buffers::new();
        let mut volume = Volume::mount(&mut disk, &mut buffers).unwrap();
        // The type gives the alignment that the disk checks.
        let data: Vec<u64> = (0..8192).collect();
        let bytes: &[u8] = bytemuck::cast_slice(&data);
        let mut aligned = vec![0u64; 8192 + 1];
        let mut file = volume.open("x", RW | OpenFlags::CREATE_NEW).unwrap();
        volume.write(&mut file, bytes).unwrap();
        file.seek(0);
        let target: &mut [u8] = bytemuck::cast_slice_mut(&mut aligned);
        assert!(volume.read_exact(&mut file, &mut target[..65536]).unwrap());
        assert_eq!(&target[..65536], bytes);
        // Not aligned.
        file.seek(0);
        assert!(volume.read_exact(&mut file, &mut target[1..65537]).unwrap());
        assert_eq!(&target[1..65537], bytes);
        volume.close(file).unwrap();
        volume.unmount().unwrap();
        assert!(
            (1..=4).contains(&disk.multi_sector_accesses),
            "{}",
            disk.multi_sector_accesses
        );
        Checker::check(&disk.data, kind);
    }
}

#[test]
fn files_can_get_space_in_one_piece() {
    on_all(|volume| {
        for name in ["a", "b", "c"] {
            write(volume, name, &pattern(20_000, 1));
        }
        volume.remove("b").unwrap();
        let mut file = volume.open("image", RW | OpenFlags::CREATE_NEW).unwrap();
        volume.allocate_contiguous(&mut file, 60_001).unwrap();
        assert_eq!(file.len(), 60_001);
        let mut buffer = [Extent::default(); 1];
        let map = volume.extents(&file, &mut buffer).unwrap();
        assert_eq!((map.extents().len(), map.sector_count()), (1, 117));
        let error = volume.allocate_contiguous(&mut file, 1);
        assert_eq!(error, Err(Error::AccessDenied));
        volume.close(file).unwrap();
        assert_eq!(volume.metadata("image").unwrap().len, 60_001);

        let mut file = volume.open("huge", RW | OpenFlags::CREATE_NEW).unwrap();
        let free = volume.free_space().unwrap();
        // There are holes, so not everything is in one piece.
        assert_eq!(
            volume.allocate_contiguous(&mut file, free),
            Err(Error::NoSpace)
        );
        volume.allocate_contiguous(&mut file, 0).unwrap();
        volume.close(file).unwrap();
    });
}

#[test]
fn extents_lead_to_the_content() {
    on_all(|volume| {
        // Two files that grow in turns get fragmented.
        let mut one = volume.open("one", RW | OpenFlags::CREATE_NEW).unwrap();
        let mut two = volume.open("two", RW | OpenFlags::CREATE_NEW).unwrap();
        let data = pattern(60_000, 9);
        for part in data.chunks(10_000) {
            volume.write(&mut one, part).unwrap();
            volume.write(&mut two, part).unwrap();
        }
        volume.flush_file(&mut one).unwrap();
        volume.close(two).unwrap();

        let mut buffer = [Extent::default(); 32];
        let map = volume.extents(&one, &mut buffer).unwrap();
        let count = map.extents().len();
        assert!((2..=12).contains(&count), "{count}");
        assert_eq!(map.sector_count(), 60_000 / 512);
        assert_eq!(map.find(60_000 / 512), None);
        let mut shared = [Extent::default(); 32];
        let mut rest = &mut shared[..];
        let first = volume.take_extents(&one, &mut rest).unwrap();
        assert_eq!((first.extents(), rest.len()), (map.extents(), 32 - count));
        let second = volume.take_extents(&one, &mut rest).unwrap();
        assert_eq!(second.extents(), first.extents());

        let mut too_small = [Extent::default(); 1];
        let error = volume.extents(&one, &mut too_small).unwrap_err();
        assert_eq!(error, Error::TooManyExtents);

        for sector in 0..map.sector_count() {
            let (place, run) = map.find(sector).unwrap();
            assert!(run >= 1 && sector + run <= map.sector_count());
            // A second volume would do, but the content is enough.
            one.seek(u64::from(sector) * 512);
            let mut bytes = [0; 512];
            assert!(volume.read_exact(&mut one, &mut bytes).unwrap());
            assert_eq!(bytes[..], data[sector as usize * 512..][..512]);
            assert_ne!(place, 0);
        }
    });
}

#[test]
fn extents_match_the_device() {
    for (kind, clusters, sectors) in FORMATS {
        let mut disk = Disk::new(format(kind, clusters, sectors));
        let mut buffers = Buffers::new();
        let mut volume = Volume::mount(&mut disk, &mut buffers).unwrap();
        let data = pattern(30_208, 5);
        let mut one = volume.open("one", RW | OpenFlags::CREATE_NEW).unwrap();
        let mut two = volume.open("two", RW | OpenFlags::CREATE_NEW).unwrap();
        for part in data.chunks(6000) {
            volume.write(&mut one, part).unwrap();
            volume.write(&mut two, &[0xFF; 6000]).unwrap();
        }
        volume.flush_file(&mut one).unwrap();
        volume.close(two).unwrap();
        let mut buffer = [Extent::default(); 32];
        let map = volume.extents(&one, &mut buffer).unwrap();
        volume.unmount().unwrap();
        let mut sector = 0;
        while let Some((place, run)) = map.find(sector) {
            let range = |start: u32| start as usize * 512..(start + run) as usize * 512;
            assert_eq!(disk.data[range(place)], data[range(sector)]);
            sector += run;
        }
        assert_eq!(sector, 59);
    }
}

#[test]
fn partitions_are_found() {
    for (kind, clusters, sectors) in FORMATS {
        let volume = format(kind, clusters, sectors);
        let mut disk = Disk::new(with_partition(&volume));
        let mut buffers = Buffers::new();
        let mut volume = Volume::mount(&mut disk, &mut buffers).unwrap();
        write(&mut volume, "x", b"1");
        assert_eq!(read(&mut volume, "x"), b"1");
        volume.unmount().unwrap();
        assert_eq!(Checker::check(&disk.data[63 * 512..], kind), 1);
    }
}

#[test]
fn unusual_volumes_are_found() {
    for (kind, clusters, sectors) in FORMATS {
        let mut volume = format(kind, clusters, sectors);
        if kind != Format::ExFat {
            volume[0] = 0xE8;
        }
        let mut data = with_partition(&volume);
        // The first partition is not on the device, the second one has no type.
        data[446 + 8..][..4].fill(0xFF);
        data[462 + 4] = 0;
        let mut disk = Disk::new(data);
        let mut buffers = Buffers::new();
        let volume = Volume::mount(&mut disk, &mut buffers).unwrap();
        assert_eq!(volume.format(), kind);
    }
}

#[test]
fn exfat_works_without_a_case_table() {
    let (kind, clusters, sectors) = FORMATS[4];
    let intact = format(kind, clusters, sectors);
    let directory = intact
        .chunks(512)
        .position(|sector| sector[32] == 0x81 && sector[64] == 0x82);
    let entry = directory.unwrap() * 512 + 64;
    // An unused entry, a table without clusters, and one that is too big.
    for (offset, bytes) in [(0, &[0x02][..]), (20, &[0; 4]), (24, &[0xFF; 8])] {
        let mut data = intact.clone();
        data[entry + offset..][..bytes.len()].copy_from_slice(bytes);
        let mut disk = Disk::new(data);
        let mut buffers = Buffers::new();
        let mut volume = Volume::mount(&mut disk, &mut buffers).unwrap();
        write(&mut volume, "\u{E4}", b"1");
        assert_eq!(read(&mut volume, "\u{C4}"), b"1");
    }
}

#[test]
fn attributes_and_times_are_stored() {
    on_all(|volume| {
        let time = Timestamp::new(2024, 2, 29, 23, 59, 58);
        volume.set_time(time);
        write(volume, "x", b"1");
        volume.create_dir("d").unwrap();
        let file = volume.metadata("x").unwrap();
        assert_eq!(file.attributes, Attributes::ARCHIVE);
        assert_eq!(file.modified, time);
        assert_eq!(file.modified.to_string(), "2024-02-29 23:59:58");
        assert!(!file.is_dir());
        let dir = volume.metadata("d").unwrap();
        assert_eq!((dir.attributes, dir.len), (Attributes::DIRECTORY, 0));
        assert!(dir.is_dir());
    });
}

#[test]
fn read_only_files_are_protected() {
    let mut disk = Disk::new(format(Format::Fat16, 4085, 1));
    let mut buffers = Buffers::new();
    let mut volume = Volume::mount(&mut disk, &mut buffers).unwrap();
    write(&mut volume, "RO.TXT", b"1");
    volume.unmount().unwrap();
    let entry = disk
        .data
        .windows(11)
        .position(|name| name == b"RO      TXT")
        .unwrap();
    disk.data[entry + 11] = 0x01;
    let mut volume = Volume::mount(&mut disk, &mut buffers).unwrap();
    assert_eq!(read(&mut volume, "ro.txt"), b"1");
    assert_eq!(volume.open("ro.txt", RW).unwrap_err(), Error::AccessDenied);
    let error = volume.open("ro.txt", OpenFlags::CREATE_ALWAYS).unwrap_err();
    assert_eq!(error, Error::AccessDenied);
    assert_eq!(volume.remove("ro.txt"), Err(Error::AccessDenied));
}

/// Entries after the end of a directory can have any content.
#[test]
fn garbage_after_the_end_stays_hidden() {
    for (kind, offset) in [(Format::Fat16, 0), (Format::ExFat, 0x60)] {
        let mut image = format(kind, 5000, 1);
        let root = if kind == Format::ExFat {
            let heap = ams_fat_mock::u32_at(&image, 88);
            (heap + ams_fat_mock::u32_at(&image, 96) - 2) as usize * 512
        } else {
            let fat = ams_fat_mock::u16_at(&image, 22);
            (1 + 2 * fat) as usize * 512
        };
        for entry in image[root + offset + 32..root + 512].chunks_mut(32) {
            entry.fill(0x85);
        }
        let mut disk = Disk::new(image);
        let mut buffers = Buffers::new();
        let mut volume = Volume::mount(&mut disk, &mut buffers).unwrap();
        assert!(list(&mut volume, "/").is_empty());
        write(&mut volume, "x", b"1");
        assert_eq!(list(&mut volume, "/"), ["x"]);
        volume.create_dir("a longer name").unwrap();
        assert_eq!(list(&mut volume, "/"), ["x", "a longer name"]);
    }
}

/// Compares random operations with a simple model.
#[test]
fn random_operations_match_a_model() {
    for (kind, clusters, sectors) in FORMATS {
        for seed in 1..6 {
            run_model(kind, clusters, sectors, seed);
        }
    }
}

fn run_model(kind: Format, clusters: u32, sectors: u32, seed: u64) {
    let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    let mut disk = Disk::new(format(kind, clusters, sectors));
    let mut buffers = Buffers::new();
    let mut volume = Volume::mount(&mut disk, &mut buffers).unwrap();
    volume.create_dir("d").unwrap();
    let mut model: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let path = |random: &mut Random| {
        let index = random.below(12);
        match index % 3 {
            0 => format!("d/file {index} with a long name"),
            1 => format!("d/F{index}"),
            _ => format!("f{index}.txt"),
        }
    };

    for step in 0..250 {
        let name = path(&mut random);
        match random.below(10) {
            0..=4 => {
                let flags = RW | OpenFlags::OPEN_ALWAYS;
                let mut file = volume.open(&name, flags).unwrap();
                let content = model.entry(name).or_default();
                for _ in 0..1 + random.below(3) {
                    let position = random.below(content.len() + 2000);
                    let data = pattern(random.below(6000), step as u8);
                    file.seek(position as u64);
                    if volume.write(&mut file, &data).is_err() {
                        break;
                    }
                    if !data.is_empty() {
                        content.resize(content.len().max(position + data.len()), 0);
                        content[position..position + data.len()].copy_from_slice(&data);
                    }
                }
                // Out of space: take over what was written.
                if file.len() != content.len() as u64 {
                    file.seek(0);
                    content.resize(file.len() as usize, 0);
                    volume.read_exact(&mut file, content).unwrap();
                }
                volume.close(file).unwrap();
            }
            5 | 6 => {
                if let Some(content) = model.get_mut(&name) {
                    let len = random.below(content.len() * 5 / 4 + 1);
                    let mut file = volume.open(&name, RW).unwrap();
                    if volume.set_len(&mut file, len as u64).is_ok() {
                        content.resize(len, 0);
                    } else {
                        content.resize(file.len() as usize, 0);
                    }
                    volume.close(file).unwrap();
                }
            }
            7 => {
                let result = volume.remove(&name);
                assert_eq!(result.is_ok(), model.remove(&name).is_some());
            }
            8 => {
                let to = path(&mut random);
                let result = volume.rename(&name, &to);
                if !model.contains_key(&name) {
                    assert_eq!(result, Err(Error::FileNotFound));
                } else if name != to && model.contains_key(&to) {
                    assert_eq!(result, Err(Error::AlreadyExists));
                } else if result.is_ok() {
                    let content = model.remove(&name).unwrap();
                    model.insert(to, content);
                }
            }
            _ => {
                let expected = model.get(&name);
                match volume.open(&name, OpenFlags::READ) {
                    Ok(_) => assert_eq!(&read(&mut volume, &name), expected.unwrap()),
                    Err(error) => {
                        assert_eq!(error, Error::FileNotFound);
                        assert!(expected.is_none());
                    }
                }
            }
        }
    }

    for (name, content) in &model {
        assert_eq!(&read(&mut volume, name), content, "{kind:?} {seed} {name}");
    }
    volume.unmount().unwrap();
    assert_eq!(Checker::check(&disk.data, kind), model.len() + 1);
}

#[test]
fn device_errors_are_passed_on() {
    for (kind, clusters, sectors) in FORMATS {
        for writes in 0..30 {
            let mut disk = Disk::new(format(kind, clusters, sectors));
            disk.writes_left = writes;
            let mut buffers = Buffers::new();
            let mut volume = Volume::mount(&mut disk, &mut buffers).unwrap();
            let result = (|| {
                volume.create_dir("a")?;
                let mut file = volume.open("a/b", RW | OpenFlags::CREATE_NEW)?;
                volume.write(&mut file, &[1; 5000])?;
                volume.close(file)?;
                volume.rename("a/b", "c")?;
                volume.remove("c")
            })();
            if let Err(error) = result {
                assert_eq!(error, Error::Device(DiskError::Broken));
            } else {
                assert!(writes > 5);
            }
        }
    }
}
