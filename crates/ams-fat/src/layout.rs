// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Boot sectors.

use crate::SECTOR_SIZE;
use crate::cache::{Mirror, Sector};

/// The first cluster number. Smaller ones are reserved.
pub(crate) const FIRST_CLUSTER: u32 = 2;

/// The size of an entry in a directory.
pub(crate) const ENTRY_SIZE: u32 = 32;

/// The kinds of file systems.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    #[doc(alias = "FS_FAT12")]
    Fat12,
    #[doc(alias = "FS_FAT16")]
    Fat16,
    #[doc(alias = "FS_FAT32")]
    Fat32,
    #[doc(alias = "FS_EXFAT")]
    ExFat,
}

/// Where everything is. All sectors count from the start of the device and the
/// end of the last cluster fits into 32 bits.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Layout {
    pub format: Format,
    pub fat_start: u32,
    pub mirror: Option<Mirror>,
    /// The first sector of the first cluster.
    pub data_start: u32,
    /// Sectors per cluster as a power of two.
    pub cluster_shift: u32,
    pub cluster_count: u32,
    /// Zero if the root directory has a fixed place.
    pub root_cluster: u32,
    pub root_start: u32,
    /// In bytes, if the root directory has a fixed place.
    pub root_size: u32,
    pub fs_info: Option<u32>,
}

pub(crate) fn get_u16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

pub(crate) fn get_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from(get_u16(bytes, offset)) | u32::from(get_u16(bytes, offset + 2)) << 16
}

pub(crate) fn get_u64(bytes: &[u8], offset: usize) -> u64 {
    u64::from(get_u32(bytes, offset)) | u64::from(get_u32(bytes, offset + 4)) << 32
}

pub(crate) fn has_signature(sector: &Sector) -> bool {
    sector[510..] == [0x55, 0xAA]
}

/// Returns the start of the four partitions in a master boot record.
pub(crate) fn partitions(sector: &Sector) -> [Option<u32>; 4] {
    core::array::from_fn(|index| {
        let entry = &sector[446 + 16 * index..][..16];
        // The type does not matter, also none at all.
        let start = get_u32(entry, 8);
        (start != 0).then_some(start)
    })
}

impl Layout {
    /// Reads the boot sector of a volume that starts at the sector `start`.
    pub fn parse(sector: &Sector, start: u32) -> Option<Self> {
        if !has_signature(sector) {
            return None;
        }
        if sector[3..11] == *b"EXFAT   " {
            Self::parse_exfat(sector, start)
        } else {
            Self::parse_fat(sector, start)
        }
    }

    fn parse_fat(sector: &Sector, start: u32) -> Option<Self> {
        let sectors_per_cluster = sector[13];
        let reserved = u32::from(get_u16(sector, 14));
        let fat_count = u32::from(sector[16]);
        let root_entries = u32::from(get_u16(sector, 17));
        let small_fat_sectors = u32::from(get_u16(sector, 22));
        if !matches!(sector[0], 0xE8 | 0xE9 | 0xEB)
            || usize::from(get_u16(sector, 11)) != SECTOR_SIZE
            || !sectors_per_cluster.is_power_of_two()
            || reserved == 0
            || !matches!(fat_count, 1 | 2)
            || !root_entries.is_multiple_of(SECTOR_SIZE as u32 / ENTRY_SIZE)
        {
            return None;
        }
        let total = match get_u16(sector, 19) {
            0 => get_u32(sector, 32),
            small => small.into(),
        };
        let fat_sectors = match small_fat_sectors {
            0 => get_u32(sector, 36),
            small => small,
        };

        let root_size = root_entries * ENTRY_SIZE;
        let system = u64::from(reserved)
            + u64::from(fat_count) * u64::from(fat_sectors)
            + u64::from(root_size) / SECTOR_SIZE as u64;
        let end = u64::from(start) + u64::from(total);
        let data = u64::from(total).checked_sub(system)?;
        if fat_sectors == 0 || end > u64::from(u32::MAX) {
            return None;
        }

        let cluster_shift = sectors_per_cluster.trailing_zeros();
        let cluster_count = data as u32 >> cluster_shift;
        let is_fat32 = small_fat_sectors == 0;
        let (format, bits) = match cluster_count {
            0 => return None,
            1..=0x0FFF_FFF4 if is_fat32 => (Format::Fat32, 32),
            1..=4084 => (Format::Fat12, 12),
            4085..=65524 => (Format::Fat16, 16),
            _ => return None,
        };
        // Only FAT32 has its root directory in clusters.
        if is_fat32 != (root_entries == 0) {
            return None;
        }
        let needed = (u64::from(cluster_count) + 2) * bits;
        if u64::from(fat_sectors) * (8 * SECTOR_SIZE as u64) < needed {
            return None;
        }

        let mut fat_start = start + reserved;
        let mut mirror = (fat_count > 1).then_some(Mirror {
            start: fat_start,
            sectors: fat_sectors,
            copies: fat_count - 1,
        });
        let mut root_cluster = 0;
        let mut fs_info = None;
        if is_fat32 {
            const MIRRORING_DISABLED: u16 = 0x80;

            let flags = get_u16(sector, 40);
            let version = get_u16(sector, 42);
            if version != 0 {
                return None;
            }
            if flags & MIRRORING_DISABLED != 0 {
                let active = u32::from(flags & 0xF);
                if active >= fat_count {
                    return None;
                }
                fat_start += active * fat_sectors;
                mirror = None;
            }
            root_cluster = get_u32(sector, 44);
            fs_info = Some(u32::from(get_u16(sector, 48)))
                .filter(|&sector| sector != 0 && sector < reserved)
                .map(|sector| start + sector);
        }

        let layout = Self {
            format,
            fat_start,
            mirror,
            data_start: start + system as u32,
            cluster_shift,
            cluster_count,
            root_cluster,
            root_start: start + system as u32 - root_size / SECTOR_SIZE as u32,
            root_size,
            fs_info,
        };
        (!is_fat32 || layout.has_cluster(root_cluster)).then_some(layout)
    }

    fn parse_exfat(sector: &Sector, start: u32) -> Option<Self> {
        let volume_sectors = get_u64(sector, 72);
        let fat_offset = get_u32(sector, 80);
        let fat_sectors = get_u32(sector, 84);
        let heap_offset = get_u32(sector, 88);
        let cluster_count = get_u32(sector, 92);
        let root_cluster = get_u32(sector, 96);
        let major_revision = sector[105];
        let sector_shift = sector[108];
        let cluster_shift = u32::from(sector[109]);
        let fat_count = sector[110];

        // The largest cluster has 32 MiB.
        if major_revision != 1
            || 1 << sector_shift.min(31) != SECTOR_SIZE
            || cluster_shift > 16
            || fat_count != 1
            || fat_offset == 0
            || !(1..=0xFFFF_FFF5).contains(&cluster_count)
        {
            return None;
        }
        let fat_end = u64::from(fat_offset) + u64::from(fat_sectors);
        let heap_end = u64::from(heap_offset) + (u64::from(cluster_count) << cluster_shift);
        let needed = (u64::from(cluster_count) + 2) * 4;
        if u64::from(fat_sectors) * (SECTOR_SIZE as u64) < needed
            || fat_end > u64::from(heap_offset)
            || heap_end > volume_sectors
            || u64::from(start) + heap_end > u64::from(u32::MAX)
        {
            return None;
        }

        let layout = Self {
            format: Format::ExFat,
            fat_start: start + fat_offset,
            mirror: None,
            data_start: start + heap_offset,
            cluster_shift,
            cluster_count,
            root_cluster,
            root_start: 0,
            root_size: 0,
            fs_info: None,
        };
        layout.has_cluster(root_cluster).then_some(layout)
    }

    pub const fn has_cluster(&self, cluster: u32) -> bool {
        cluster >= FIRST_CLUSTER && cluster - FIRST_CLUSTER < self.cluster_count
    }

    /// Returns the cluster number after the last one.
    pub const fn end_cluster(&self) -> u32 {
        FIRST_CLUSTER + self.cluster_count
    }

    /// Returns the size of a cluster in bytes.
    pub const fn cluster_size(&self) -> u32 {
        (SECTOR_SIZE as u32) << self.cluster_shift
    }

    /// Returns the first sector of a cluster.
    pub const fn cluster_sector(&self, cluster: u32) -> u32 {
        self.data_start + ((cluster - FIRST_CLUSTER) << self.cluster_shift)
    }

    /// Returns the number of clusters for `len` bytes, or `None` if the volume
    /// does not have so many.
    pub fn clusters_for(&self, len: u64) -> Option<u32> {
        let clusters = len.div_ceil(self.cluster_size().into());
        u32::try_from(clusters)
            .ok()
            .filter(|&clusters| clusters <= self.cluster_count)
    }
}
