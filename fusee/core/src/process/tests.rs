// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use std::vec;
use std::vec::Vec;

use super::*;

const LOADER: u64 = 0x0100_0000_0000_0001;
const FIRMWARE: TargetFirmware = TargetFirmware::V10_0_0;

/// The longest match, which is also the size of the blocks in the test data.
const BLOCK: usize = 18;

/// Random blocks, most of which are there more than once in a row.
fn bytes(seed: u32, len: usize) -> Vec<u8> {
    let mut state = seed;
    let mut next = || {
        state = state.wrapping_mul(0x41C6_4E6D).wrapping_add(0x3039);
        (state >> 16) as u8
    };
    let mut bytes: Vec<u8> = Vec::new();
    while bytes.len() < len {
        if next() % 4 == 0 || bytes.is_empty() {
            bytes.extend((0..BLOCK).map(|_| next()));
        } else {
            bytes.extend_from_within(bytes.len() - BLOCK..);
        }
    }
    bytes.truncate(len);
    bytes
}

/// Compresses data like [`bytes`] returns it.
fn pack(data: &[u8]) -> Vec<u8> {
    // The stream goes from the end of the data to its start.
    let mut stream = Vec::new();
    let mut best = (0, data.len());
    let mut at = data.len();
    let (mut bit, mut flags) = (0_u8, 0);
    while at > 0 {
        if bit == 0 {
            bit = 0x80;
            flags = stream.len();
            stream.push(0);
        }
        let is_repeated = |back: &usize| data.get(at + BLOCK - back) == Some(&data[at - back]);
        let length = (1..=at.min(BLOCK)).take_while(is_repeated).count();
        if length >= 3 {
            stream[flags] |= bit;
            stream.extend([(length as u8 - 3) << 4, BLOCK as u8 - 3]);
            at -= length;
        } else {
            at -= 1;
            stream.push(data[at]);
        }
        bit >>= 1;
        if stream.len() + at < best.0 + best.1 {
            best = (stream.len(), at);
        }
    }
    let (size, plain) = best;
    stream.truncate(size);
    stream.reverse();
    let total = stream.len() + 12;
    let mut packed = [&data[..plain], &stream].concat();
    for value in [total, 12, data.len() - plain - total] {
        packed.extend((value as u32).to_le_bytes());
    }
    packed
}

struct Kip {
    header: ProcessHeader,
    segments: [Vec<u8>; 3],
}

impl Kip {
    fn new(program_id: u64, addresses: [u32; 3], sizes: [u32; 3]) -> Self {
        let mut header = ProcessHeader {
            magic: ProcessHeader::MAGIC,
            program_id,
            name: *b"process\0\0\0\0\0",
            ..ProcessHeader::zeroed()
        };
        for (index, segment) in header.segments.iter_mut().enumerate() {
            segment.address = addresses[index];
            segment.size = sizes[index];
            segment.attribute = 0x1000 + index as u32;
        }
        header.bss_address = addresses[2] + sizes[2];
        header.bss_size = 0x500;
        header.capabilities = [u32::MAX; 32];
        header.capabilities[0] = program_id as u32;
        let seed = program_id as u32;
        Self {
            header,
            segments: [0, 1, 2].map(|index| bytes(seed + index as u32, sizes[index] as usize)),
        }
    }

    fn file(mut self, packed: u8) -> Vec<u8> {
        self.header.flags = 0x38 | packed;
        for (index, segment) in self.segments.iter_mut().enumerate() {
            if packed & 1 << index != 0 {
                *segment = pack(segment);
            }
            self.header.segments[index].packed_size = segment.len() as u32;
        }
        let mut file = bytemuck::bytes_of(&self.header).to_vec();
        file.extend(self.segments.concat());
        file
    }
}

/// A process that is big enough for the changes to the version 10.0.0.
fn file_system() -> Vec<u8> {
    Kip::new(
        FS_PROGRAM_ID,
        [0, 0x14_0000, 0x18_0000],
        [0x13_F123, 0x3_0010, 0x4321],
    )
    .file(7)
}

fn emummc() -> Vec<u8> {
    let mut kip = Kip::new(0x99, [0, 0x3000, 0x4000], [0x2100, 0x200, 0x300]);
    kip.header.bss_size = 0x1D00;
    kip.file(0)
}

fn mesosphere(layout: &[u8; 4]) -> Vec<u8> {
    let mut kernel = bytes(5, 0x5554);
    kernel[4..8].copy_from_slice(layout);
    kernel[8..12].copy_from_slice(&0x1230_u32.to_le_bytes());
    kernel
}

fn hash_of(version: FsVersion) -> Sha256Hash {
    let mut hash = [0; 32];
    hash[..8].copy_from_slice(&fs_version::hash_start(version));
    hash
}

fn checksum(data: &[u8]) -> u64 {
    data.iter().fold(0xCBF2_9CE4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x100_0000_01B3)
    })
}

fn build(kernel: &[u8], emummc: Option<&[u8]>, keep: bool, firmware: TargetFirmware) -> Vec<u8> {
    let (loader, file_system) = (
        Kip::new(LOADER, [0, 0x20, 0x40], [9, 7, 5]).file(0),
        file_system(),
    );
    let mut processes = ProcessList::new();
    processes.add(Process::from_file(&loader).unwrap()).unwrap();
    let file_system = Process::from_file(&file_system).unwrap();
    processes.add(file_system).unwrap();
    let emummc = emummc.map(|file| Process::from_file(file).unwrap());
    let changes = FileSystemChanges::new(&hash_of(FsVersion::V10_0_0), emummc, keep).unwrap();
    assert_eq!(changes.version_number(), 29);
    let mut output = vec![0xEE; 0x40_0000];
    let size = build_package2(&mut output, kernel, &processes, &changes, firmware).unwrap();
    output.truncate(size);
    output
}

/// The checksums are those of the same package from upstream's code.
#[test]
fn builds_the_package_of_upstream() {
    let emummc = emummc();
    let cases = [
        (b"MSS0", false, false, FIRMWARE),
        (b"MSS1", false, true, FIRMWARE),
        (b"MSS1", true, false, FIRMWARE),
        (b"MSS1", true, true, TargetFirmware::V1_0_0),
    ];
    let checksums = cases.map(|(layout, with_emummc, keep, firmware)| {
        let package = build(
            &mesosphere(layout),
            with_emummc.then_some(&emummc),
            keep,
            firmware,
        );
        checksum(&package)
    });
    let expected = [
        0x58A8_34A7_ACDE_FEA9,
        0xBAA0_F6BB_6A56_61CE,
        0x8777_EC96_6F3D_3E6C,
        0x5EAC_C758_522E_0471,
    ];
    assert_eq!(checksums, expected);
}

#[test]
fn the_package_is_valid() {
    let package = build(&mesosphere(b"MSS1"), None, false, FIRMWARE);
    let header: Package2Header = bytemuck::pod_read_unaligned(&package[..0x200]);
    assert!(header.meta.is_valid() && header.meta.is_version_valid());
    assert_eq!(header.meta.size() as usize, package.len());
    // The offset in the kernel leads to the list.
    let place = 0x200 + 0x1230;
    let offset = u64::from_le_bytes(*package[place..].first_chunk().unwrap());
    let list = &package[place + offset as usize..];
    let loader = find_in_list(list, LOADER).unwrap();
    assert_eq!(loader.file().len(), 0x100 + 9 + 7 + 5);
    let process = find_in_list(list, FS_PROGRAM_ID).unwrap();
    assert!(process.file() == file_system());
}

#[test]
fn applies_the_changes() {
    let package = build(&mesosphere(b"MSS0"), Some(&emummc()), true, FIRMWARE);
    let list = &package[0x200 + 0x5554..];
    let process = find_in_list(list, FS_PROGRAM_ID).unwrap();
    let header = process.header();
    assert_eq!(header.flags, 0x38 | 4);
    let addresses = header.segments.map(|segment| segment.address);
    assert_eq!(addresses, [0, 0x14_6000, 0x18_6000]);
    let [code, constants, variables] = process.segments(&header);
    let plain = Kip::new(
        FS_PROGRAM_ID,
        [0, 0x14_0000, 0x18_0000],
        [0x13_F123, 0x3_0010, 0x4321],
    );
    // The first change is in the constants of this process, the second one in
    // its code.
    let (update, check) = (0x14_DF09 - 0x100 - 0x14_0000, 0x13_BF90 - 0x100);
    let code = &code[0x6000..];
    assert!(code[..check] == plain.segments[0][..check]);
    assert_eq!(code[check..][..8], *b"\xE0\x03\x1F\x2A\xC0\x03\x5F\xD6");
    assert!(code[check + 8..] == plain.segments[0][check + 8..]);
    assert!(constants[..update] == plain.segments[1][..update]);
    assert_eq!(constants[update], 0x80);
    assert!(constants[update + 1..] == plain.segments[1][update + 1..]);
    assert!(variables == pack(&plain.segments[2]));
}

#[test]
fn the_first_process_with_an_identifier_stays() {
    let [first, second] = [1, 2].map(|size| Kip::new(LOADER, [0; 3], [size, 0, 0]).file(0));
    let mut processes = ProcessList::new();
    processes.add(Process::from_file(&first).unwrap()).unwrap();
    processes.add(Process::from_file(&second).unwrap()).unwrap();
    assert_eq!(processes.iter().count(), 1);
    assert_eq!(processes.find(LOADER).unwrap().file(), first);

    let files: Vec<_> = (0..81)
        .map(|id| Kip::new(id, [0; 3], [0; 3]).file(0))
        .collect();
    let mut processes = ProcessList::new();
    let results = files
        .iter()
        .map(|file| processes.add(Process::from_file(file).unwrap()));
    let results: Vec<_> = results.collect();
    assert!(results[..80].iter().all(Result::is_ok));
    assert_eq!(results[80], Err(Error::TooManyKips));
}

fn installed(kernel_size: u32, payloads: &[u8]) -> InstalledPackage<'_> {
    let mut header = Package2Header::zeroed();
    header.meta.payload_sizes[0] = kernel_size;
    InstalledPackage::new(&header, payloads)
}

fn list(files: &[Vec<u8>]) -> Vec<u8> {
    let header = ListHeader {
        magic: ListHeader::MAGIC,
        size: 0,
        process_count: files.len() as u32,
        reserved: 0,
    };
    [bytemuck::bytes_of(&header), &files.concat()].concat()
}

#[test]
fn finds_the_installed_file_system() {
    let file = Kip::new(FS_PROGRAM_ID, [0, 8, 16], [8, 8, 8]).file(0);
    let other = Kip::new(LOADER, [0, 8, 16], [3, 0, 0]).file(0);
    let list = list(&[other, file.clone()]);
    let mut kernel = vec![0xFF; 0x2000];
    kernel.extend(&list);
    let find = |kernel: &[u8], firmware| {
        let mut processes = ProcessList::new();
        let process = processes.file_system(installed(0x2000, kernel), firmware);
        process.map(|process| process.file().to_vec())
    };
    let missing = Err(Error::MissingInitialProcesses);
    assert_eq!(find(&kernel, TargetFirmware::V7_0_0).unwrap(), file);
    assert_eq!(find(&kernel, TargetFirmware::V8_0_0), missing);
    assert_eq!(find(&kernel, TargetFirmware::V17_0_0), missing);
    let mut old = kernel.clone();
    old[0x40..0x44].fill(0);
    old[0x60..0x64].copy_from_slice(&0x2000_u32.to_le_bytes());
    assert_eq!(find(&old, TargetFirmware::V16_0_0).unwrap(), file);
    let mut new = kernel.clone();
    // A branch to the offset 0x800.
    new[..4].copy_from_slice(&0x1400_0200_u32.to_le_bytes());
    new[0x900..0x904].copy_from_slice(&(0x2000_u32 - 0x900).to_le_bytes());
    new[0x904..0x908].fill(0);
    assert_eq!(find(&new, TargetFirmware::V17_0_0).unwrap(), file);
    // The offsets of a damaged kernel do not lead anywhere.
    old[0x60..0x64].copy_from_slice(&0x2001_u32.to_le_bytes());
    assert_eq!(find(&old, TargetFirmware::V16_0_0), missing);
    assert_eq!(find(&new[..0x902], TargetFirmware::V17_0_0), missing);
    assert_eq!(find(&[], TargetFirmware::V17_0_0), missing);
    assert_eq!(find(&[], TargetFirmware::V7_0_0), missing);
    assert_eq!(
        find(&kernel[..kernel.len() - 1], TargetFirmware::V7_0_0),
        Err(Error::MissingFs)
    );
}

#[test]
fn processes_must_have_all_segments() {
    let file = Kip::new(LOADER, [0, 8, 16], [8, 8, 8]).file(0);
    assert!(Process::from_file(&file).is_some());
    assert!(Process::from_file(&file[..file.len() - 1]).is_none());
    assert!(Process::from_file(&file[..0xFF]).is_none());
    assert!(Process::from_file(&[&file[..], &[0]].concat()).is_none());
    assert!(Process::first(&[&file[..], &[0]].concat()).is_some());
    let mut damaged = file.clone();
    damaged[0] = b'X';
    assert!(Process::from_file(&damaged).is_none());
    // Sizes that are too big for the sum.
    let mut damaged = file;
    for segment in 0..3 {
        damaged[0x28 + segment * 0x10..][..4].fill(0xFF);
    }
    assert!(Process::from_file(&damaged).is_none());
}

#[test]
fn unknown_versions_are_only_fine_without_changes() {
    let emummc = emummc();
    let emummc = Process::from_file(&emummc);
    let new = |emummc, keep| FileSystemChanges::new(&[0; 32], emummc, keep);
    assert_eq!(new(None, false).unwrap().version_number(), 77);
    assert_eq!(new(emummc, false), Err(Error::UnknownFs));
    assert_eq!(new(None, true), Err(Error::UnknownFs));
}

#[test]
fn refuses_damaged_parts() {
    let build = |kernel: &[u8], file: &[u8], emummc: Option<&[u8]>, size: usize| {
        let mut processes = ProcessList::new();
        processes.add(Process::from_file(file).unwrap())?;
        let emummc = emummc.map(|file| Process::from_file(file).unwrap());
        let changes = FileSystemChanges::new(&hash_of(FsVersion::V10_0_0), emummc, true)?;
        build_package2(&mut vec![0; size], kernel, &processes, &changes, FIRMWARE)
    };
    let (kernel, file, emummc) = (mesosphere(b"MSS1"), file_system(), emummc());
    let error = |kernel: &[u8], file: &[u8], emummc: &[u8]| {
        build(kernel, file, Some(emummc), 0x40_0000).err()
    };
    assert_eq!(error(&kernel, &file, &emummc), None);
    assert_eq!(
        build(&kernel, &file, None, 0x17_0000).err(),
        Some(Error::Package2TooBig)
    );
    assert_eq!(
        error(&mesosphere(b"MSS2"), &file, &emummc),
        Some(Error::UnknownMesosphere)
    );
    assert_eq!(
        error(&kernel[..0x1237], &file, &emummc),
        Some(Error::InvalidMesosphere)
    );
    assert_eq!(error(&[], &file, &emummc), Some(Error::UnknownMesosphere));

    let with_word = |file: &[u8], offset: usize, value: u32| {
        let mut file = file.to_vec();
        file[offset..][..4].copy_from_slice(&value.to_le_bytes());
        file
    };
    // The end of the variables, the flags, the address of the constants.
    for (offset, value) in [(0x54, 0x1CFF), (0x1C, 0x0100_0000), (0x30, 0xFFFF_F000)] {
        let emummc = with_word(&emummc, offset, value);
        assert_eq!(
            error(&kernel, &file, &emummc),
            Some(Error::InvalidEmummcKip)
        );
    }
    // The size of the code, and the address of the constants, which moves the
    // first change out of them.
    for (offset, value) in [(0x24, 0x10), (0x24, 0x13_F11C), (0x30, 0x10_0000)] {
        let file = with_word(&file, offset, value);
        assert_eq!(error(&kernel, &file, &emummc), Some(Error::DamagedFs));
    }
    // Code may be smaller than its place.
    let file = with_word(&file, 0x24, 0x13_F124);
    assert_eq!(error(&kernel, &file, &emummc), None);
}
