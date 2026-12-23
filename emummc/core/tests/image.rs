// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) 2019 m4xw <m4x@m4xw.net>
// Copyright (c) 2019 Atmosphere-NX

//! Requests to images on SD cards that exist only in memory.

#[path = "../../../crates/ams-fat/tests/support/mod.rs"]
mod support;

use ams_emummc::{
    FILE_PATH_SIZE, FatalReason, Image, ImageMemory, MAX_EXTENTS, MAX_FILES, MountError,
    OutOfRange, Partition, Run, Storage, TransferError,
};
use ams_fat::{Buffers, Extent, ExtentMap, Format, OpenFlags, SECTOR_SIZE, Volume};
use support::{Disk, DiskError, Random, format};

const FOLDER: &str = "emuMMC/SD00";
const PARTITIONS: [Partition; 3] = [Partition::Boot0, Partition::Boot1, Partition::UserData];

fn files(path: &str) -> Storage {
    let mut bytes = [0; 0x80];
    bytes[..path.len()].copy_from_slice(path.as_bytes());
    Storage::Files { path: bytes }
}

/// Aligned like the buffers of the file system process.
fn buffer(sectors: usize) -> Vec<u64> {
    vec![0; sectors * SECTOR_SIZE / 8]
}

fn content(seed: u64, sectors: usize) -> Vec<u8> {
    let mut random = Random(seed);
    (0..sectors * SECTOR_SIZE / 8)
        .flat_map(|_| random.next().to_le_bytes())
        .collect()
}

/// Creates a card with files whose pieces are all over the place.
fn card(kind: Format, files: &[(&str, &[u8])]) -> Disk {
    let clusters = if kind == Format::Fat32 {
        65_525
    } else {
        20_000
    };
    let mut disk = Disk::new(format(kind, clusters, 1));
    let mut buffers = Buffers::new();
    let mut volume = Volume::mount(&mut disk, &mut buffers).unwrap();
    for folder in ["emuMMC", FOLDER, "emuMMC/SD00/eMMC"] {
        volume.create_dir(folder).unwrap();
    }
    let mut open: Vec<_> = files
        .iter()
        .map(|(name, data)| {
            let path = format!("{FOLDER}/eMMC/{name}");
            let flags = OpenFlags::WRITE | OpenFlags::CREATE_NEW;
            (volume.open(&path, flags).unwrap(), *data)
        })
        .collect();
    let mut size = 0;
    while open.iter().any(|(_, data)| !data.is_empty()) {
        for (file, data) in &mut open {
            size = size % 7 + 1;
            let part = data
                .split_off(..data.len().min(size * SECTOR_SIZE))
                .unwrap();
            volume.write(file, part).unwrap();
        }
    }
    for (file, _) in open {
        volume.close(file).unwrap();
    }
    volume.unmount().unwrap();
    disk
}

fn memory(extents: &mut [Extent]) -> ImageMemory<'_> {
    ImageMemory {
        files: Box::leak(Box::new([ExtentMap::EMPTY; MAX_FILES])),
        extents,
        path: Box::leak(Box::new([0xFF; FILE_PATH_SIZE])),
    }
}

fn mount<'a>(
    disk: &mut Disk,
    path: &str,
    extents: &'a mut [Extent],
) -> Result<Image<'a>, MountError<DiskError>> {
    let sectors = (disk.data.len() / SECTOR_SIZE) as u32;
    Image::mount(
        &files(path),
        disk,
        sectors,
        &mut Buffers::new(),
        memory(extents),
    )
}

#[test]
fn partitions_are_behind_each_other() {
    let image = Image::Partition {
        start_sector: 0x8000,
        card_sectors: 0x2_0000,
    };
    let map = |partition, sector, count| {
        image
            .map(partition, sector, count)
            .map(|mut runs| (runs.next(), runs.next()))
    };
    let run = |sector, count| Ok((Some(Run { sector, count }), None));
    assert_eq!(map(Partition::Boot0, 0, 1), run(0x8000, 1));
    assert_eq!(map(Partition::Boot0, 0x1FFF, 1), run(0x9FFF, 1));
    assert_eq!(map(Partition::Boot0, 0x1FFF, 2), Err(OutOfRange));
    assert_eq!(map(Partition::Boot1, 0x10, 0x20), run(0xA010, 0x20));
    assert_eq!(map(Partition::Boot1, 0x2000, 1), Err(OutOfRange));
    assert_eq!(map(Partition::UserData, 0, 0x1_4000), run(0xC000, 0x1_4000));
    assert_eq!(map(Partition::UserData, 0, 0x1_4001), Err(OutOfRange));
    assert_eq!(map(Partition::UserData, 5, 0), Ok((None, None)));
    assert_eq!(
        map(Partition::UserData, u32::MAX, u32::MAX),
        Err(OutOfRange)
    );

    let image = Image::Partition {
        start_sector: u32::MAX,
        card_sectors: u32::MAX,
    };
    for partition in PARTITIONS {
        assert_eq!(image.map(partition, 0, 1).unwrap_err(), OutOfRange);
        assert_eq!(image.map(partition, 1, 1).unwrap_err(), OutOfRange);
    }
}

#[test]
fn numbers_of_partitions_match_the_process() {
    assert_eq!(Partition::from_raw(0), Some(Partition::UserData));
    assert_eq!(Partition::from_raw(1), Some(Partition::Boot0));
    assert_eq!(Partition::from_raw(2), Some(Partition::Boot1));
    assert_eq!(Partition::from_raw(3), None);
}

#[test]
fn without_an_image_every_request_fails() {
    let mut disk = Disk::new(vec![0; 0x1000]);
    let mut buffers = Buffers::new();
    let image = Image::mount(&Storage::None, &mut disk, 8, &mut buffers, memory(&mut [])).unwrap();
    disk.accesses_left = 0;
    for partition in PARTITIONS {
        let data = &mut buffer(1);
        let data = bytemuck::cast_slice_mut(data);
        assert_eq!(
            image.read(&mut disk, partition, 0, data),
            Err(TransferError::OutOfRange)
        );
        assert_eq!(
            image.write(&mut disk, partition, 0, data),
            Err(TransferError::OutOfRange)
        );
    }
    assert_eq!(
        image.reset_invalid_patrol(&mut disk, &mut Buffers::new()),
        Ok(false)
    );
}

#[test]
fn requests_can_cross_files() {
    const PART: usize = 300;

    for kind in [Format::Fat16, Format::Fat32, Format::ExFat] {
        let boot = [content(1, 40), content(2, 50)];
        let mut user = content(3, 3 * PART + 123);
        let mut parts = vec![("BOOT0", &boot[0][..]), ("BOOT1", &boot[1][..])];
        parts.extend(
            ["00", "01", "02", "03"]
                .into_iter()
                .zip(user.chunks(PART * 512)),
        );
        let mut disk = card(kind, &parts);

        let mut extents = vec![Extent::default(); MAX_EXTENTS];
        let image = mount(&mut disk, FOLDER, &mut extents).unwrap();
        let Image::Files(files) = image else {
            panic!("{image:?}");
        };
        assert_eq!(files.sector_count(), 3 * PART as u64 + 123);

        for (partition, data) in [(Partition::Boot0, &boot[0]), (Partition::Boot1, &boot[1])] {
            let sectors = data.len() / 512;
            let mut words = buffer(sectors);
            let bytes = bytemuck::cast_slice_mut(&mut words);
            image.read(&mut disk, partition, 0, bytes).unwrap();
            assert_eq!(bytes, data);
        }

        let total = user.len() / 512;
        let mut random = Random(9);
        for round in 0..300 {
            let sector = random.below(total);
            let count = 1 + random.below((total - sector).min(2 * PART + 5));
            let range = sector * 512..(sector + count) * 512;
            let mut words = buffer(count);
            let bytes: &mut [u8] = bytemuck::cast_slice_mut(&mut words);
            if round % 3 == 0 {
                bytes.copy_from_slice(&content(100 + round, count));
                image
                    .write(&mut disk, Partition::UserData, sector as u32, bytes)
                    .unwrap();
                user[range].copy_from_slice(bytes);
            } else {
                image
                    .read(&mut disk, Partition::UserData, sector as u32, bytes)
                    .unwrap();
                assert!(bytes == &user[range], "{sector} {count}");
            }
        }

        // The file system agrees about the content.
        let mut buffers = Buffers::new();
        let mut volume = Volume::mount(&mut disk, &mut buffers).unwrap();
        for (i, data) in user.chunks(PART * 512).enumerate() {
            let path = format!("{FOLDER}/eMMC/0{i}");
            let mut file = volume.open(&path, OpenFlags::READ).unwrap();
            let mut bytes = vec![0; data.len()];
            assert!(volume.read_exact(&mut file, &mut bytes).unwrap());
            assert!(bytes == data, "{path}");
        }
    }
}

#[test]
fn requests_past_the_end_do_not_touch_the_card() {
    let data = content(4, 64);
    // The second of three files is too short, so there is a gap.
    let mut disk = card(
        Format::Fat16,
        &[
            ("BOOT0", &data[..512 * 8]),
            ("BOOT1", &data[..512 * 9 + 100]),
            ("00", &data),
            ("01", &data[..512 * 60]),
            ("02", &data[..512 * 10 + 511]),
        ],
    );
    let mut extents = vec![Extent::default(); MAX_EXTENTS];
    let image = mount(&mut disk, FOLDER, &mut extents).unwrap();

    disk.accesses_left = 0;
    disk.writes_left = 0;
    for (partition, sector, count) in [
        (Partition::Boot0, 0, 9),
        (Partition::Boot0, 8, 1),
        (Partition::Boot1, 9, 1),
        (Partition::Boot1, u32::MAX, 2),
        (Partition::UserData, 60, 65),
        (Partition::UserData, 124, 1),
        (Partition::UserData, 100, 40),
        (Partition::UserData, 128, 11),
        (Partition::UserData, 138, 1),
        (Partition::UserData, 192, 1),
        (Partition::UserData, u32::MAX, 1),
        (Partition::UserData, u32::MAX - 1, 8),
    ] {
        let mut words = buffer(count);
        let bytes = bytemuck::cast_slice_mut(&mut words);
        let read = image.read(&mut disk, partition, sector, bytes);
        let write = image.write(&mut disk, partition, sector, bytes);
        let expected = Err(TransferError::OutOfRange);
        assert_eq!((read, write), (expected, expected), "{sector} {count}");
        assert!(bytes.iter().all(|byte| *byte == 0));
    }

    disk.accesses_left = u32::MAX;
    let mut words = buffer(64);
    let bytes: &mut [u8] = bytemuck::cast_slice_mut(&mut words);
    image
        .read(&mut disk, Partition::UserData, 60, bytes)
        .unwrap();
    assert_eq!(bytes[..512 * 4], data[512 * 60..]);
    assert_eq!(bytes[512 * 4..], data[..512 * 60]);
    image
        .read(&mut disk, Partition::UserData, 128, &mut bytes[..512 * 10])
        .unwrap();
    assert_eq!(bytes[..512 * 10], data[..512 * 10]);
}

#[test]
fn errors_of_the_card_are_errors_of_the_request() {
    let data = content(5, 64);
    let parts = [("BOOT0", &data[..]), ("BOOT1", &data), ("00", &data)];
    let mut disk = card(Format::Fat16, &parts);
    let mut extents = vec![Extent::default(); MAX_EXTENTS];
    let image = mount(&mut disk, FOLDER, &mut extents).unwrap();

    let mut words = buffer(64);
    let bytes = bytemuck::cast_slice_mut(&mut words);
    let runs = image.map(Partition::UserData, 0, 64).unwrap().count() as u32;
    assert!(runs > 1);
    for accesses in 0..runs {
        disk.accesses_left = accesses;
        assert_eq!(
            image.read(&mut disk, Partition::UserData, 0, bytes),
            Err(TransferError::Device(DiskError::TooManyAccesses))
        );
    }
    disk.accesses_left = runs;
    assert_eq!(image.read(&mut disk, Partition::UserData, 0, bytes), Ok(()));

    // No failure during mounting may look like an image that is just smaller.
    let mut accesses = 0;
    loop {
        let mut extents = vec![Extent::default(); MAX_EXTENTS];
        disk.accesses_left = accesses;
        match mount(&mut disk, FOLDER, &mut extents) {
            Ok(image) => {
                disk.accesses_left = u32::MAX;
                assert_eq!(image.read(&mut disk, Partition::UserData, 0, bytes), Ok(()));
                break;
            }
            Err(MountError::FileSystem(error) | MountError::File(error)) => {
                assert_eq!(error, ams_fat::Error::Device(DiskError::TooManyAccesses));
            }
            Err(error) => panic!("{error:?}"),
        }
        accesses += 1;
    }
    assert!(accesses > 5);
}

#[test]
fn incomplete_images_are_refused() {
    let data = content(6, 20);
    let reason = |disk: &mut Disk, path: &str, extents: usize| {
        let mut extents = vec![Extent::default(); extents];
        mount(disk, path, &mut extents).unwrap_err().reason()
    };

    let parts = [("BOOT0", &data[..]), ("BOOT1", &data), ("00", &data)];
    let mut complete = card(Format::ExFat, &parts);
    assert_eq!(
        reason(&mut complete, FOLDER, 3),
        FatalReason::FatfsMemExhaustion
    );
    for path in ["emuMMC/SD01", "", "emuMMC"] {
        assert_eq!(reason(&mut complete, path, 512), FatalReason::FatfsFileOpen);
    }
    let mut disk = Disk::new(vec![0; 1 << 20]);
    assert_eq!(reason(&mut disk, FOLDER, 512), FatalReason::FatfsMount);

    for missing in 0..3 {
        let mut parts = parts.to_vec();
        parts.remove(missing);
        let mut disk = card(Format::ExFat, &parts);
        assert_eq!(reason(&mut disk, FOLDER, 512), FatalReason::FatfsFileOpen);
    }
    let parts = [("BOOT0", &data[..]), ("BOOT1", &data), ("00", &[])];
    let mut disk = card(Format::Fat16, &parts);
    assert_eq!(reason(&mut disk, FOLDER, 512), FatalReason::FatfsFileOpen);

    let storage = Storage::Files { path: [0xFF; 0x80] };
    let error =
        Image::mount(&storage, &mut disk, 0, &mut Buffers::new(), memory(&mut [])).unwrap_err();
    assert_eq!(error, MountError::InvalidPath);
}

#[test]
fn no_more_than_32_files() {
    let data = content(7, 2);
    let names: Vec<_> = (0..33).map(|i| format!("{i:02}")).collect();
    let mut parts = vec![("BOOT0", &data[..]), ("BOOT1", &data)];
    parts.extend(names.iter().map(|name| (&name[..], &data[..])));
    let mut disk = card(Format::Fat16, &parts);
    let mut extents = vec![Extent::default(); MAX_EXTENTS];
    let image = mount(&mut disk, FOLDER, &mut extents).unwrap();
    assert!(image.map(Partition::UserData, 0, 64).is_ok());
    assert!(image.map(Partition::UserData, 64, 1).is_err());
}

#[test]
fn invalid_patrol_state_is_reset() {
    const PATROL: usize = 0xC20;

    let mut boot = vec![0x77; (PATROL + 1) * 512];
    let user = content(8, 100);
    for (offset, is_valid) in [(0u32, true), (100, true), (101, false), (u32::MAX, false)] {
        boot[PATROL * 512 + 0x20..][..4].copy_from_slice(&offset.to_le_bytes());

        let parts = [("BOOT0", &boot[..]), ("BOOT1", &user), ("00", &user)];
        let mut on_files = card(Format::Fat16, &parts);
        let mut extents = vec![Extent::default(); MAX_EXTENTS];
        let files = mount(&mut on_files, FOLDER, &mut extents).unwrap();

        // The state is compared with the size of the card.
        let mut on_partition = Disk::new(vec![0; 0x5000 * 512]);
        on_partition.data[512..][..boot.len()].copy_from_slice(&boot);
        let partition = Image::Partition {
            start_sector: 1,
            card_sectors: 0x5000,
        };
        let is_valid_on_partition = offset <= 0x5000;

        for (image, disk, is_valid) in [
            (files, &mut on_files, is_valid),
            (partition, &mut on_partition, is_valid_on_partition),
        ] {
            assert_eq!(
                image.reset_invalid_patrol(disk, &mut Buffers::new()),
                Ok(!is_valid)
            );
            assert_eq!(
                image.reset_invalid_patrol(disk, &mut Buffers::new()),
                Ok(false)
            );
            let mut words = buffer(PATROL + 1);
            let bytes: &mut [u8] = bytemuck::cast_slice_mut(&mut words);
            image.read(disk, Partition::Boot0, 0, bytes).unwrap();
            let (before, state) = bytes.split_at(PATROL * 512);
            assert!(before == &boot[..PATROL * 512]);
            if is_valid {
                assert_eq!(state, &boot[PATROL * 512..]);
            } else {
                assert_eq!(state, [0; 512]);
            }
        }
    }

    // Images without this part of the boot partition are left alone.
    let parts = [("BOOT0", &user[..]), ("BOOT1", &user), ("00", &user)];
    let mut disk = card(Format::Fat16, &parts);
    let mut extents = vec![Extent::default(); MAX_EXTENTS];
    let image = mount(&mut disk, FOLDER, &mut extents).unwrap();
    assert_eq!(
        image.reset_invalid_patrol(&mut disk, &mut Buffers::new()),
        Err(TransferError::OutOfRange)
    );
}
