// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Decides which storage the system starts from, and finds package 2 on it.

use core::ops::Range;

use ams_exo_boot::{EmummcConfiguration, EmummcPath, EmummcStorage};
use bytemuck::{Pod, Zeroable};

use crate::{Error, Result, ini};

pub const SECTOR_SIZE: usize = 0x200;

/// Where the boot partition and the user data start in the partition of an
/// emuMMC, in sectors.
pub const PARTITION_BOOT0: u32 = 0;
pub const PARTITION_USER_DATA: u32 = (8 << 20) / SECTOR_SIZE as u32;
pub const BOOT0_SECTORS: u32 = (4 << 20) / SECTOR_SIZE as u32;

/// The settings in `emummc.ini`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Settings<'a> {
    is_enabled: bool,
    id: u32,
    sector: u32,
    path: &'a [u8],
    nintendo_path: &'a [u8],
}

impl<'a> Settings<'a> {
    #[doc(alias = "ConfigureEmummc")]
    pub fn parse(text: &'a [u8]) -> Result<Self> {
        let mut settings = Self::default();
        for entry in ini::section(text, "emummc")? {
            match entry.key {
                b"enabled" => settings.is_enabled = entry.value.first() != Some(&b'0'),
                b"id" => settings.id = entry.hexadecimal(),
                b"sector" => settings.sector = entry.hexadecimal(),
                b"path" => settings.path = entry.value,
                b"nintendo_path" => settings.nintendo_path = entry.value,
                _ => {}
            }
        }
        Ok(settings)
    }

    /// Returns the configuration for the system. It has no version of the file
    /// system process yet. `is_directory` looks for a folder on the SD card.
    pub fn configuration(
        &self,
        is_directory: impl FnOnce(&str) -> bool,
    ) -> Result<EmummcConfiguration> {
        let is_files = || {
            let path = core::str::from_utf8(self.path);
            path.is_ok_and(|path| !path.is_empty() && is_directory(path))
        };
        let storage = if !self.is_enabled {
            EmummcStorage::None
        } else if self.sector > 0 {
            EmummcStorage::Partition {
                start_sector: self.sector.into(),
            }
        } else if is_files() {
            EmummcStorage::Files {
                path: configuration_path(self.path),
            }
        } else {
            return Err(Error::InvalidEmummcSettings);
        };
        let directory = configuration_path(self.nintendo_path);
        Ok(EmummcConfiguration::new(storage, self.id, 0, directory))
    }
}

/// Cuts paths off that are too long.
fn configuration_path(path: &[u8]) -> EmummcPath {
    let mut output = [0; size_of::<EmummcPath>()];
    let len = path.len().min(output.len() - 1);
    output[..len].copy_from_slice(&path[..len]);
    output
}

/// The start of the user data, right after the first sector.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[doc(alias = "GptHeader")]
struct TableHeader {
    signature: [u8; 8],
    revision: u32,
    header_size: u32,
    header_crc32: u32,
    reserved0: u32,
    my_sector: u64,
    other_sector: u64,
    first_usable_sector: u64,
    last_usable_sector: u64,
    disk_id: [u8; 16],
    entries_sector: u64,
    entry_count: u32,
    entry_size: u32,
    entries_crc32: u32,
    reserved1: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[doc(alias = "GptPartitionEntry")]
struct TableEntry {
    kind: [u8; 16],
    id: [u8; 16],
    first_sector: u64,
    last_sector: u64,
    attributes: u64,
    name: [u16; 36],
}

/// The partition table, which is at the second sector of the user data.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[doc(alias = "Gpt")]
pub struct PartitionTable {
    header: TableHeader,
    padding: [[u8; 0x20]; 13],
    entries: [TableEntry; 128],
}

const _: () = {
    assert!(size_of::<TableHeader>() == 0x60);
    assert!(size_of::<TableEntry>() == 0x80);
    assert!(size_of::<PartitionTable>() == 0x4200);
};

impl PartitionTable {
    pub const SECTOR: u32 = 1;

    /// Returns the sectors of the partition with package 2 for the normal
    /// start of the system.
    pub fn package2(&self) -> Result<Range<u32>> {
        const NAME: &[u8] = b"BCPKG2-1-Normal-Main\0";

        if self.header.signature != *b"EFI PART" {
            return Err(Error::InvalidPartitionTable);
        }
        let entries = self.entries.get(..self.header.entry_count as usize);
        let entries = entries.ok_or(Error::TooManyPartitions)?;
        let entry = entries.iter().rev().find(|entry| {
            let name = entry.name[..NAME.len()].iter().copied();
            entry.first_sector >= self.header.first_usable_sector
                && name.eq(NAME.iter().copied().map(u16::from))
        });
        let entry = entry.ok_or(Error::MissingPackage2)?;
        let start = u32::try_from(entry.first_sector);
        let last = u32::try_from(entry.last_sector);
        match (start, last) {
            (Ok(start), Ok(last)) if start <= last && last < u32::MAX => Ok(start..last + 1),
            _ => Err(Error::InvalidPartitionTable),
        }
    }
}

/// Splits a read of the user data into reads of the files that it is stored in.
///
/// All files have the size of the first one, except for the last one. Each part
/// is the number of a file, the offset in it and the range in the buffer.
pub fn split_read(
    offset: u64,
    size: usize,
    file_size: u64,
) -> impl Iterator<Item = (u64, u64, Range<usize>)> {
    let mut done = 0;
    core::iter::from_fn(move || {
        let position = offset.checked_add(done as u64)?;
        let file = position.checked_div(file_size)?;
        let file_offset = position % file_size;
        let part = (file_size - file_offset).min((size - done) as u64) as usize;
        let range = done..done + part;
        done = range.end;
        (part > 0).then_some((file, file_offset, range))
    })
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;

    fn configuration(text: &str, folders: &[&str]) -> Result<EmummcConfiguration> {
        Settings::parse(text.as_bytes())?.configuration(|path| folders.contains(&path))
    }

    fn path(text: &str) -> EmummcPath {
        configuration_path(text.as_bytes())
    }

    #[test]
    fn reads_the_settings() {
        let partition = configuration(
            "[emummc]\nenabled=1\nsector=0x8000\nid=0x12ab\npath=emuMMC/RAW1\nnintendo_path=emuMMC/RAW1/Nintendo\n",
            &[],
        )
        .unwrap();
        assert!(partition.is_active());
        assert_eq!(partition.base.id, 0x12AB);
        assert_eq!(partition.directory_path, path("emuMMC/RAW1/Nintendo"));
        let storage = EmummcStorage::Partition {
            start_sector: 0x8000,
        };
        assert_eq!(partition.storage(), Some(storage));

        let text = "[emummc]\nenabled=yes\nsector=0\npath=emuMMC/SD00\n[other]\nenabled=0\n";
        let files = configuration(text, &["emuMMC/SD00"]).unwrap();
        let storage = EmummcStorage::Files {
            path: path("emuMMC/SD00"),
        };
        assert_eq!(files.storage(), Some(storage));
        assert_eq!(files.directory_path, [0; 0x80]);
    }

    #[test]
    fn the_real_storage_is_the_default() {
        for text in [
            "",
            "[emummc]\nsector=5\n",
            "[emummc]\nenabled=0\nsector=5\nid=3",
        ] {
            let configuration = configuration(text, &[]).unwrap();
            assert!(configuration.is_valid() && !configuration.is_active());
        }
    }

    #[test]
    fn refuses_wrong_settings() {
        // An empty value counts as enabled.
        for text in [
            "enabled=1\n",
            "enabled=\n",
            "enabled=1\npath=missing\n",
            "enabled=1\npath=\n",
        ] {
            let text = std::format!("[emummc]\n{text}");
            let result = configuration(&text, &["other", ""]);
            assert_eq!(result, Err(Error::InvalidEmummcSettings), "{text}");
        }
        let result = configuration("enabled=1\n", &[]);
        assert_eq!(result, Err(Error::DamagedConfiguration));
    }

    #[test]
    fn paths_always_end() {
        let long = [b'a'; 0x90];
        let path = configuration_path(&long);
        assert_eq!((path[0x7E], path[0x7F]), (b'a', 0));
    }

    fn table(partitions: &[(&str, u64, u64)]) -> PartitionTable {
        let mut table = PartitionTable::zeroed();
        table.header.signature = *b"EFI PART";
        table.header.first_usable_sector = 0x22;
        table.header.entry_count = partitions.len() as u32;
        for (entry, (name, first, last)) in table.entries.iter_mut().zip(partitions) {
            (entry.first_sector, entry.last_sector) = (*first, *last);
            for (output, unit) in entry.name.iter_mut().zip(name.encode_utf16()) {
                *output = unit;
            }
        }
        table
    }

    const NAME: &str = "BCPKG2-1-Normal-Main";

    #[test]
    fn finds_the_partition() {
        let table = table(&[
            ("PRODINFO", 0x22, 0x1FFF),
            (NAME, 0x5000, 0x8FFF),
            ("BCPKG2-1-Normal-Main2", 0x9000, 0x9FFF),
            // This one is in the space of the table.
            (NAME, 0x21, 0x30),
        ]);
        assert_eq!(table.package2(), Ok(0x5000..0x9000));
    }

    #[test]
    fn checks_the_table() {
        let mut damaged = table(&[(NAME, 0x5000, 0x8FFF)]);
        damaged.header.signature[0] = 0;
        assert_eq!(damaged.package2(), Err(Error::InvalidPartitionTable));
        damaged = table(&[(NAME, 0x5000, 0x8FFF)]);
        damaged.header.entry_count = 129;
        assert_eq!(damaged.package2(), Err(Error::TooManyPartitions));
        damaged.header.entry_count = 0;
        assert_eq!(damaged.package2(), Err(Error::MissingPackage2));
        for (first, last) in [
            (0x5000, 0x4FFF),
            (1 << 32, (1 << 32) + 1),
            (0x5000, u64::MAX),
            (0x5000, 0xFFFF_FFFF),
        ] {
            let table = table(&[(NAME, first, last)]);
            assert_eq!(table.package2(), Err(Error::InvalidPartitionTable));
        }
    }

    #[test]
    fn splits_reads_at_the_ends_of_files() {
        let split = |offset, size| split_read(offset, size, 0x100).collect::<Vec<_>>();
        assert_eq!(split(0x20, 0x40), [(0, 0x20, 0..0x40)]);
        assert_eq!(
            split(0x1F0, 0x130),
            [
                (1, 0xF0, 0..0x10),
                (2, 0, 0x10..0x110),
                (3, 0, 0x110..0x130)
            ]
        );
        assert_eq!(split(0x100, 0), []);
        assert_eq!(split_read(5, 5, 0).count(), 0);
        assert_eq!(split_read(u64::MAX, 2, 0x100).count(), 1);
    }
}
