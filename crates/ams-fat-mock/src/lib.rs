// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Volumes in memory for tests, and a check of them that shares no code with `ams-fat`. The crate is
//! empty on the console.

#![cfg_attr(any(target_os = "horizon", target_os = "none"), no_std)]
#![cfg(not(any(target_os = "horizon", target_os = "none")))]
#![forbid(unsafe_code)]

use ams_fat::{BlockDevice, Format, SECTOR_SIZE};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiskError {
    OutOfRange,
    /// The limit of accesses is reached, which means an endless loop.
    TooManyAccesses,
    Broken,
}

pub const ALIGNMENT: usize = 8;

#[derive(Clone, Debug)]
pub struct Disk {
    pub data: Vec<u8>,
    pub accesses_left: u32,
    /// Writes fail once this gets to zero.
    pub writes_left: u32,
    pub multi_sector_accesses: u32,
}

impl Disk {
    pub fn new(data: Vec<u8>) -> Self {
        Self {
            data,
            accesses_left: u32::MAX,
            writes_left: u32::MAX,
            multi_sector_accesses: 0,
        }
    }

    fn range(&mut self, sector: u32, buffer: &[u8]) -> Result<core::ops::Range<usize>, DiskError> {
        assert!(buffer.len().is_multiple_of(SECTOR_SIZE) && !buffer.is_empty());
        assert!(buffer.as_ptr().addr().is_multiple_of(ALIGNMENT));
        self.accesses_left = self
            .accesses_left
            .checked_sub(1)
            .ok_or(DiskError::TooManyAccesses)?;
        if buffer.len() > SECTOR_SIZE {
            self.multi_sector_accesses += 1;
        }
        let start = sector as usize * SECTOR_SIZE;
        let end = start + buffer.len();
        if end > self.data.len() {
            return Err(DiskError::OutOfRange);
        }
        Ok(start..end)
    }
}

impl BlockDevice for Disk {
    type Error = DiskError;

    const BUFFER_ALIGNMENT: usize = ALIGNMENT;

    fn read(&mut self, sector: u32, buffer: &mut [u8]) -> Result<(), DiskError> {
        let range = self.range(sector, buffer)?;
        buffer.copy_from_slice(&self.data[range]);
        Ok(())
    }

    fn write(&mut self, sector: u32, buffer: &[u8]) -> Result<(), DiskError> {
        let range = self.range(sector, buffer)?;
        self.writes_left = self.writes_left.checked_sub(1).ok_or(DiskError::Broken)?;
        self.data[range].copy_from_slice(buffer);
        Ok(())
    }
}

fn put(data: &mut [u8], offset: usize, bytes: &[u8]) {
    data[offset..offset + bytes.len()].copy_from_slice(bytes);
}

pub fn u16_at(data: &[u8], offset: usize) -> u32 {
    u16::from_le_bytes(data[offset..offset + 2].try_into().unwrap()).into()
}

pub fn u32_at(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap())
}

pub fn u64_at(data: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(data[offset..offset + 8].try_into().unwrap())
}

/// Creates an empty file system without partitions.
pub fn format(format: Format, clusters: u32, sectors_per_cluster: u32) -> Vec<u8> {
    match format {
        Format::ExFat => format_exfat(clusters, sectors_per_cluster),
        _ => format_fat(format, clusters, sectors_per_cluster),
    }
}

/// Puts a file system into the second partition of a larger image.
pub fn with_partition(volume: &[u8]) -> Vec<u8> {
    const START: usize = 63;

    let mut data = vec![0; START * SECTOR_SIZE];
    // The first partition has something else.
    put(&mut data, 446 + 4, &[0x83]);
    put(&mut data, 446 + 8, &1u32.to_le_bytes());
    put(&mut data, 462 + 4, &[0x0C]);
    put(&mut data, 462 + 8, &(START as u32).to_le_bytes());
    put(&mut data, 510, &[0x55, 0xAA]);
    data.extend_from_slice(volume);
    data
}

fn format_fat(format: Format, clusters: u32, sectors_per_cluster: u32) -> Vec<u8> {
    let bits = match format {
        Format::Fat12 => 12,
        Format::Fat16 => 16,
        _ => 32,
    };
    let is_fat32 = format == Format::Fat32;
    let reserved = if is_fat32 { 32 } else { 1 };
    let root_entries = if is_fat32 { 0 } else { 64 };
    let fat_sectors = ((clusters + 2) * bits).div_ceil(8 * 512);
    let total = reserved + 2 * fat_sectors + root_entries / 16 + clusters * sectors_per_cluster;

    let mut data = vec![0; total as usize * SECTOR_SIZE];
    put(&mut data, 0, &[0xEB, 0x3C, 0x90]);
    put(&mut data, 11, &512u16.to_le_bytes());
    data[13] = sectors_per_cluster as u8;
    put(&mut data, 14, &(reserved as u16).to_le_bytes());
    data[16] = 2;
    put(&mut data, 17, &(root_entries as u16).to_le_bytes());
    data[21] = 0xF8;
    put(&mut data, 32, &total.to_le_bytes());
    if is_fat32 {
        put(&mut data, 36, &fat_sectors.to_le_bytes());
        put(&mut data, 44, &2u32.to_le_bytes());
        put(&mut data, 48, &1u16.to_le_bytes());
        let info = SECTOR_SIZE;
        put(&mut data, info, &0x4161_5252u32.to_le_bytes());
        put(&mut data, info + 484, &0x6141_7272u32.to_le_bytes());
        put(&mut data, info + 488, &(clusters - 1).to_le_bytes());
        put(&mut data, info + 492, &3u32.to_le_bytes());
        put(&mut data, info + 510, &[0x55, 0xAA]);
    } else {
        put(&mut data, 22, &(fat_sectors as u16).to_le_bytes());
    }
    put(&mut data, 510, &[0x55, 0xAA]);

    for copy in 0..2 {
        let fat = ((reserved + copy * fat_sectors) * 512) as usize;
        match format {
            Format::Fat12 => put(&mut data, fat, &[0xF8, 0xFF, 0xFF]),
            Format::Fat16 => put(&mut data, fat, &[0xF8, 0xFF, 0xFF, 0xFF]),
            _ => put(
                &mut data,
                fat,
                &[
                    0xF8, 0xFF, 0xFF, 0x0F, 0xFF, 0xFF, 0xFF, 0x0F, 0xFF, 0xFF, 0xFF, 0x0F,
                ],
            ),
        }
    }
    data
}

/// An upper case table with some letters outside of ASCII. It maps U+0131 to
/// itself, unlike Unicode.
fn case_table() -> Vec<u8> {
    let mut units: Vec<u16> = (0..0x80u8)
        .map(|unit| unit.to_ascii_uppercase().into())
        .collect();
    // Identity up to 0xE0, then the letters of Latin-1.
    units.extend([0xFFFF, 0xE0 - 0x80]);
    units.extend((0xE0..0xFF).map(|unit: u16| if unit == 0xF7 { unit } else { unit - 0x20 }));
    units.push(0x178);
    units.extend([0xFFFF, 0xFFFF - 0x100]);
    units.push(0xFFFF);
    units.iter().flat_map(|unit| unit.to_le_bytes()).collect()
}

fn format_exfat(clusters: u32, sectors_per_cluster: u32) -> Vec<u8> {
    let cluster_size = sectors_per_cluster as usize * 512;
    let fat_sectors = ((clusters + 2) * 4).div_ceil(512);
    let heap = (24 + fat_sectors).next_multiple_of(sectors_per_cluster);
    let total = heap + clusters * sectors_per_cluster;
    let table = case_table();
    let bitmap_size = clusters.div_ceil(8) as usize;
    let bitmap_clusters = bitmap_size.div_ceil(cluster_size) as u32;
    let table_clusters = table.len().div_ceil(cluster_size) as u32;
    let table_start = 2 + bitmap_clusters;
    let root = table_start + table_clusters;

    let mut data = vec![0; total as usize * SECTOR_SIZE];
    put(&mut data, 0, b"\xEB\x76\x90EXFAT   ");
    put(&mut data, 72, &u64::from(total).to_le_bytes());
    put(&mut data, 80, &24u32.to_le_bytes());
    put(&mut data, 84, &fat_sectors.to_le_bytes());
    put(&mut data, 88, &heap.to_le_bytes());
    put(&mut data, 92, &clusters.to_le_bytes());
    put(&mut data, 96, &root.to_le_bytes());
    put(&mut data, 104, &0x100u16.to_le_bytes());
    data[108] = 9;
    data[109] = sectors_per_cluster.trailing_zeros() as u8;
    data[110] = 1;
    put(&mut data, 510, &[0x55, 0xAA]);

    let fat = 24 * 512;
    let mut link =
        |cluster: u32, value: u32| put(&mut data, fat + cluster as usize * 4, &value.to_le_bytes());
    link(0, 0xFFFF_FFF8);
    link(1, u32::MAX);
    for (first, count) in [
        (2, bitmap_clusters),
        (table_start, table_clusters),
        (root, 1),
    ] {
        for cluster in first..first + count - 1 {
            link(cluster, cluster + 1);
        }
        link(first + count - 1, u32::MAX);
    }

    let position = |cluster: u32| (heap + (cluster - 2) * sectors_per_cluster) as usize * 512;
    for bit in 0..(root + 1 - 2) as usize {
        data[position(2) + bit / 8] |= 1 << (bit % 8);
    }
    put(&mut data, position(table_start), &table);
    let checksum = table.iter().fold(0u32, |sum, &byte| {
        sum.rotate_right(1).wrapping_add(byte.into())
    });

    let directory = position(root);
    data[directory] = 0x83;
    data[directory + 32] = 0x81;
    put(&mut data, directory + 32 + 20, &2u32.to_le_bytes());
    put(
        &mut data,
        directory + 32 + 24,
        &(bitmap_size as u64).to_le_bytes(),
    );
    data[directory + 64] = 0x82;
    put(&mut data, directory + 64 + 4, &checksum.to_le_bytes());
    put(&mut data, directory + 64 + 20, &table_start.to_le_bytes());
    put(
        &mut data,
        directory + 64 + 24,
        &(table.len() as u64).to_le_bytes(),
    );
    data
}

/// Reads an image from its boot sector and checks that every cluster belongs to
/// exactly one file and that the counts agree.
#[derive(Debug)]
pub struct Checker<'a> {
    data: &'a [u8],
    format: Format,
    fat: usize,
    heap: usize,
    cluster_size: usize,
    clusters: u32,
    used: Vec<bool>,
}

impl<'a> Checker<'a> {
    /// Returns the number of files and directories.
    pub fn check(data: &'a [u8], format: Format) -> usize {
        let is_exfat = format == Format::ExFat;
        let (fat, heap, cluster_size, clusters, root);
        if is_exfat {
            fat = u32_at(data, 80) as usize * 512;
            heap = u32_at(data, 88) as usize * 512;
            cluster_size = 512 << data[109];
            clusters = u32_at(data, 92);
            root = u32_at(data, 96);
        } else {
            fat = u16_at(data, 14) as usize * 512;
            let fat_size = match u16_at(data, 22) {
                0 => u32_at(data, 36),
                size => size,
            } as usize
                * 512;
            let (first, second) = data[fat..fat + 2 * fat_size].split_at(fat_size);
            assert!(first == second, "the tables differ");
            heap = fat + 2 * fat_size + u16_at(data, 17) as usize * 32;
            cluster_size = usize::from(data[13]) * 512;
            clusters = ((data.len() - heap) / cluster_size) as u32;
            root = if format == Format::Fat32 {
                u32_at(data, 44)
            } else {
                0
            };
        }
        let mut this = Checker {
            data,
            format,
            fat,
            heap,
            cluster_size,
            clusters,
            used: vec![false; clusters as usize + 2],
        };

        let count = if is_exfat {
            this.check_exfat_dir(root, 0, false, true)
        } else if root == 0 {
            let start = this.heap - u16_at(data, 17) as usize * 32;
            this.check_fat_entries(&data[start..this.heap], 0, None)
        } else {
            let clusters = this.chain(root);
            let bytes = this.content(&clusters);
            this.check_fat_entries(&bytes, root, None)
        };
        this.check_allocation();
        count
    }

    fn link(&self, cluster: u32) -> u32 {
        let index = cluster as usize;
        match self.format {
            Format::Fat12 => {
                let pair = u16_at(self.data, self.fat + index * 3 / 2);
                pair >> (index % 2 * 4) & 0xFFF
            }
            Format::Fat16 => u16_at(self.data, self.fat + index * 2),
            Format::Fat32 => u32_at(self.data, self.fat + index * 4) & 0x0FFF_FFFF,
            Format::ExFat => u32_at(self.data, self.fat + index * 4),
        }
    }

    fn claim(&mut self, cluster: u32) {
        assert!(
            (2..self.clusters + 2).contains(&cluster),
            "bad cluster {cluster}"
        );
        assert!(
            !self.used[cluster as usize],
            "cluster {cluster} is used twice"
        );
        self.used[cluster as usize] = true;
    }

    fn chain(&mut self, first: u32) -> Vec<u32> {
        let end = match self.format {
            Format::Fat12 => 0xFF8,
            Format::Fat16 => 0xFFF8,
            Format::Fat32 => 0x0FFF_FFF8,
            Format::ExFat => 0xFFFF_FFF8,
        };
        let mut chain = vec![];
        let mut cluster = first;
        while cluster < end {
            self.claim(cluster);
            chain.push(cluster);
            cluster = self.link(cluster);
        }
        chain
    }

    fn content(&self, clusters: &[u32]) -> Vec<u8> {
        clusters
            .iter()
            .flat_map(|cluster| {
                let start = self.heap + (cluster - 2) as usize * self.cluster_size;
                &self.data[start..start + self.cluster_size]
            })
            .copied()
            .collect()
    }

    fn check_fat_entries(&mut self, bytes: &[u8], own: u32, parent: Option<u32>) -> usize {
        let mut count = 0;
        let mut names = vec![];
        let mut long: Vec<&[u8]> = vec![];
        for (index, entry) in bytes.chunks(32).enumerate() {
            if entry[0] == 0 {
                break;
            }
            if entry[0] == 0xE5 {
                assert!(long.is_empty(), "a long name without a file");
                continue;
            }
            if entry[11] == 0x0F {
                assert_eq!(entry[0] & 0x40 != 0, long.is_empty());
                long.push(entry);
                continue;
            }
            let first = u16_at(entry, 26) | u16_at(entry, 20) << 16;
            if entry[0] == b'.' {
                let expected = if index == 0 { own } else { parent.unwrap() };
                assert_eq!(first, expected, "link {index} of a directory");
                continue;
            }

            let checksum = entry[..11]
                .iter()
                .fold(0u8, |sum, byte| sum.rotate_right(1).wrapping_add(*byte));
            for (index, part) in long.iter().enumerate() {
                assert_eq!(usize::from(part[0] & 0x3F), long.len() - index);
                assert_eq!(part[13], checksum);
            }
            long.clear();
            assert!(!names.contains(&&entry[..11]), "a short name exists twice");
            names.push(&entry[..11]);

            count += 1;
            let len = u32_at(entry, 28) as usize;
            let clusters = if first == 0 {
                vec![]
            } else {
                self.chain(first)
            };
            if entry[11] & 0x10 != 0 {
                assert_eq!(len, 0);
                let content = self.content(&clusters);
                let is_root = parent.is_none();
                count +=
                    self.check_fat_entries(&content, first, Some(if is_root { 0 } else { own }));
            } else {
                assert_eq!(clusters.len(), len.div_ceil(self.cluster_size));
            }
        }
        assert!(long.is_empty());
        count
    }

    fn check_exfat_dir(
        &mut self,
        first: u32,
        len: usize,
        contiguous: bool,
        is_root: bool,
    ) -> usize {
        let clusters = self.exfat_clusters(first, len, contiguous);
        if !is_root {
            assert_eq!(clusters.len() * self.cluster_size, len);
        }
        let bytes = self.content(&clusters);
        let mut count = 0;
        let mut entries = bytes.chunks(32);
        while let Some(entry) = entries.next() {
            match entry[0] {
                0 => break,
                0x81 | 0x82 if is_root => {
                    let size = u64_at(entry, 24) as usize;
                    self.exfat_clusters(u32_at(entry, 20), size, false);
                }
                0x85 => {
                    let mut set = entry.to_vec();
                    for _ in 0..entry[1] {
                        set.extend_from_slice(entries.next().expect("the set is cut off"));
                    }
                    let checksum = set
                        .iter()
                        .enumerate()
                        .filter(|(index, _)| *index != 2 && *index != 3)
                        .fold(0u16, |sum, (_, byte)| {
                            sum.rotate_right(1).wrapping_add((*byte).into())
                        });
                    assert_eq!(u32::from(checksum), u16_at(entry, 2));
                    assert!(set[32..64][0] == 0xC0 && set[64] == 0xC1);

                    let stream = &set[32..64];
                    let len = u64_at(stream, 24) as usize;
                    assert!(u64_at(stream, 8) as usize <= len);
                    let contiguous = stream[1] & 2 != 0;
                    let first = u32_at(stream, 20);
                    count += 1;
                    if entry[4] & 0x10 != 0 {
                        count += self.check_exfat_dir(first, len, contiguous, false);
                    } else {
                        let clusters = self.exfat_clusters(first, len, contiguous);
                        assert_eq!(clusters.len(), len.div_ceil(self.cluster_size));
                    }
                }
                other => assert!(other & 0x80 == 0 || other == 0x83, "entry {other:#x}"),
            }
        }
        count
    }

    fn exfat_clusters(&mut self, first: u32, len: usize, contiguous: bool) -> Vec<u32> {
        if first == 0 {
            assert!(len == 0 && !contiguous);
            return vec![];
        }
        if !contiguous {
            return self.chain(first);
        }
        let clusters: Vec<_> = (first..).take(len.div_ceil(self.cluster_size)).collect();
        for &cluster in &clusters {
            self.claim(cluster);
        }
        clusters
    }

    fn check_allocation(&self) {
        let mut free = 0;
        for cluster in 2..self.clusters + 2 {
            let is_allocated = if self.format == Format::ExFat {
                let bit = cluster as usize - 2;
                self.data[self.heap + bit / 8] >> (bit % 8) & 1 != 0
            } else {
                self.link(cluster) != 0
            };
            assert_eq!(
                is_allocated, self.used[cluster as usize],
                "cluster {cluster}"
            );
            free += u32::from(!is_allocated);
        }
        if self.format == Format::Fat32 {
            assert_eq!(u32_at(self.data, 512 + 488), free);
        }
    }
}

/// A small generator of random numbers, so that failures repeat.
#[derive(Debug)]
pub struct Random(pub u64);

impl Random {
    pub fn next_u64(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    pub fn below(&mut self, end: usize) -> usize {
        (self.next_u64() % end as u64) as usize
    }
}
