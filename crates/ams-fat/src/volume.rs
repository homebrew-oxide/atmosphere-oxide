// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use crate::cache::{Cache, Slot};
use crate::chain::{Chain, Cursor};
use crate::directory::Search;
use crate::layout::{self, FIRST_CLUSTER, Layout, get_u32, get_u64};
use crate::name::Name;
use crate::{
    BlockDevice, Buffers, Error, Format, MAX_NAME_LEN, Result, SECTOR_SIZE, Timestamp, case,
};

/// Where the upper case table of an exFAT volume is.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CaseTable {
    start: u32,
    /// In bytes.
    size: u32,
    checksum: u32,
}

/// A mounted file system.
///
/// Changes stay in memory until [`Self::flush`] or [`Self::unmount`], or until
/// their buffer is needed for something else.
#[doc(alias = "FATFS")]
pub struct Volume<'a, D> {
    pub(crate) cache: Cache<'a, D>,
    /// Missing while [`Self::with_search`] lends it.
    search: Option<&'a mut Search>,
    pub(crate) layout: Layout,
    /// The first sector of the allocation bitmap of exFAT.
    pub(crate) bitmap_start: u32,
    case_table: Option<CaseTable>,
    /// Where the search for free clusters starts.
    pub(crate) next_free: u32,
    pub(crate) free_count: Option<u32>,
    pub(crate) is_fs_info_dirty: bool,
    pub(crate) time: Timestamp,
}

impl<D> fmt::Debug for Volume<'_, D> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Volume")
            .field("layout", &self.layout)
            .field("free_count", &self.free_count)
            .finish_non_exhaustive()
    }
}

impl<'a, D: BlockDevice> Volume<'a, D> {
    /// Finds the first file system on the device, which can be in one of the
    /// four primary partitions or use all of the device.
    #[doc(alias = "f_mount")]
    pub fn mount(device: D, buffers: &'a mut Buffers) -> Result<Self, D::Error> {
        let mut cache = Cache::new(device, &mut buffers.sectors);
        let layout = find_volume(&mut cache)?;
        cache.set_mirror(layout.mirror);
        let mut volume = Self {
            cache,
            search: Some(&mut buffers.search),
            layout,
            bitmap_start: 0,
            case_table: None,
            next_free: FIRST_CLUSTER,
            free_count: None,
            is_fs_info_dirty: false,
            time: Timestamp::DEFAULT,
        };
        if layout.format == Format::ExFat {
            volume.find_system_files()?;
        } else {
            volume.read_fs_info()?;
        }
        Ok(volume)
    }

    /// Lends the space for a search to `f`, which must not do the same again.
    pub(crate) fn with_search<R>(&mut self, f: impl FnOnce(&mut Self, &mut Search) -> R) -> R {
        let search = self.search.take().expect("there is one search at a time");
        let result = f(self, search);
        self.search = Some(search);
        result
    }

    /// Writes all changes and returns the device.
    #[doc(alias = "f_unmount")]
    pub fn unmount(mut self) -> Result<D, D::Error> {
        self.flush()?;
        Ok(self.cache.into_device())
    }

    /// Writes all changes, except for the size of files that were not flushed.
    pub fn flush(&mut self) -> Result<(), D::Error> {
        self.write_fs_info()?;
        Ok(self.cache.flush()?)
    }

    pub const fn format(&self) -> Format {
        self.layout.format
    }

    /// Returns the size of the smallest unit of allocation in bytes.
    pub const fn cluster_size(&self) -> u32 {
        self.layout.cluster_size()
    }

    /// Returns the size of the space for files in bytes.
    pub fn total_space(&self) -> u64 {
        u64::from(self.layout.cluster_count) * u64::from(self.layout.cluster_size())
    }

    /// Returns the free space in bytes. The first call can take long, because
    /// it has to read the whole allocation table.
    #[doc(alias = "f_getfree")]
    pub fn free_space(&mut self) -> Result<u64, D::Error> {
        let count = match self.free_count {
            Some(count) => count,
            None => self.count_free()?,
        };
        self.free_count = Some(count);
        Ok(u64::from(count) * u64::from(self.layout.cluster_size()))
    }

    /// Sets the time that new and changed files get.
    #[doc(alias = "get_fattime")]
    pub fn set_time(&mut self, time: Timestamp) {
        self.time = time;
    }

    /// The information about free space of FAT32 is only a hint.
    fn read_fs_info(&mut self) -> Result<(), D::Error> {
        let Some(sector) = self.layout.fs_info else {
            return Ok(());
        };
        let info = self.cache.get(Slot::Metadata, sector)?;
        if get_u32(info, 0) != 0x4161_5252
            || get_u32(info, 484) != 0x6141_7272
            || !layout::has_signature(info)
        {
            self.layout.fs_info = None;
            return Ok(());
        }
        let free_count = get_u32(info, 488);
        let next_free = get_u32(info, 492);
        self.free_count = Some(free_count).filter(|&count| count <= self.layout.cluster_count);
        if self.layout.has_cluster(next_free) {
            self.next_free = next_free;
        }
        Ok(())
    }

    fn write_fs_info(&mut self) -> Result<(), D::Error> {
        if let (Some(sector), true) = (self.layout.fs_info, self.is_fs_info_dirty) {
            let info = self.cache.modify(Slot::Metadata, sector)?;
            let free_count = self.free_count.unwrap_or(u32::MAX);
            info[488..492].copy_from_slice(&free_count.to_le_bytes());
            info[492..496].copy_from_slice(&self.next_free.to_le_bytes());
        }
        self.is_fs_info_dirty = false;
        Ok(())
    }

    /// Finds the allocation bitmap and the upper case table of exFAT.
    fn find_system_files(&mut self) -> Result<(), D::Error> {
        const BITMAP: u8 = 0x81;
        const CASE_TABLE: u8 = 0x82;
        const MAX_CASE_TABLE_SIZE: u64 = 0x2_0000;

        let mut has_bitmap = false;
        let mut root = self.root();
        while !has_bitmap || self.case_table.is_none() {
            let Some(slot) = self.next_slot(&mut root)? else {
                break;
            };
            let entry = self.read_slot(slot)?;
            let first = get_u32(entry, 20);
            let size = get_u64(entry, 24);
            let checksum = get_u32(entry, 4);
            match entry[0] {
                0 => break,
                BITMAP => {
                    if size < u64::from(self.layout.cluster_count.div_ceil(8)) {
                        return Err(Error::Corrupted);
                    }
                    self.bitmap_start = self.system_file(first, size)?;
                    has_bitmap = true;
                }
                CASE_TABLE if size <= MAX_CASE_TABLE_SIZE => {
                    self.case_table = match self.system_file(first, size) {
                        Ok(start) => Some(CaseTable {
                            start,
                            size: size as u32,
                            checksum,
                        }),
                        Err(Error::Corrupted) => None,
                        Err(error) => return Err(error),
                    };
                }
                _ => {}
            }
        }
        // Without a table, the rules of this crate count.
        has_bitmap.then_some(()).ok_or(Error::Corrupted)
    }

    /// Returns the first sector of a file that must be in one piece.
    fn system_file(&mut self, first: u32, size: u64) -> Result<u32, D::Error> {
        let chain = Chain::linked(first);
        let count = self.layout.clusters_for(size).ok_or(Error::Corrupted)?;
        if count == 0 || !self.layout.has_cluster(first) {
            return Err(Error::Corrupted);
        }
        let mut cursor = Cursor::new(chain);
        for index in 1..count {
            if !self.advance(chain, &mut cursor)? || cursor.cluster != first + index {
                return Err(Error::Corrupted);
            }
        }
        Ok(self.layout.cluster_sector(first))
    }

    /// Converts a name to upper case, so that names can be compared.
    pub(crate) fn fold(&mut self, name: &mut Name) -> Result<(), D::Error> {
        // The table of a volume must agree with this for ASCII.
        let is_ascii = name.units().iter().all(|&unit| unit < 0x80);
        match self.case_table {
            Some(table) if !is_ascii => self.fold_with_table(name, table),
            _ => {
                for unit in name.units_mut() {
                    *unit = case::to_upper(*unit);
                }
                Ok(())
            }
        }
    }

    /// Other systems find names on exFAT through a hash of the upper case, so
    /// it has to come from the table on the volume.
    fn fold_with_table(&mut self, name: &mut Name, table: CaseTable) -> Result<(), D::Error> {
        let mut folder = Folder::default();
        let sectors = table.size.div_ceil(SECTOR_SIZE as u32);
        for index in 0..sectors {
            let size = (table.size - index * SECTOR_SIZE as u32).min(SECTOR_SIZE as u32);
            let sector = self.cache.get(Slot::Metadata, table.start + index)?;
            folder.fold(name.units_mut(), &sector[..size as usize]);
        }
        if folder.checksum != table.checksum {
            return Err(Error::Corrupted);
        }
        Ok(())
    }
}

/// Changes a name while the parts of an upper case table pass by.
#[derive(Default)]
struct Folder {
    checksum: u32,
    /// What the next entry of the table is for.
    character: u32,
    is_skip: bool,
    /// One bit for each unit. It changes only once, even if the result is in the
    /// table, too.
    is_done: [u32; MAX_NAME_LEN.div_ceil(32)],
}

impl Folder {
    fn fold(&mut self, units: &mut [u16], table: &[u8]) {
        /// Comes before the number of characters that stay the same.
        const SKIP: u16 = 0xFFFF;

        self.checksum = table.iter().fold(self.checksum, |sum, &byte| {
            sum.rotate_right(1).wrapping_add(byte.into())
        });
        for pair in table.as_chunks().0 {
            let value = u16::from_le_bytes(*pair);
            if self.is_skip {
                self.character += u32::from(value);
                self.is_skip = false;
            } else if value == SKIP && self.character < u32::from(SKIP) {
                self.is_skip = true;
            } else {
                for (i, unit) in units.iter_mut().enumerate() {
                    let (word, bit) = (i / 32, 1 << (i % 32));
                    if u32::from(*unit) == self.character && self.is_done[word] & bit == 0 {
                        *unit = value;
                        self.is_done[word] |= bit;
                    }
                }
                self.character += 1;
            }
        }
    }
}

fn find_volume<D: BlockDevice>(cache: &mut Cache<'_, D>) -> Result<Layout, D::Error> {
    let sector = cache.get(Slot::Metadata, 0)?;
    if let Some(layout) = Layout::parse(sector, 0) {
        return Ok(layout);
    }
    if !layout::has_signature(sector) {
        return Err(Error::NoFileSystem);
    }
    let mut result = Err(Error::NoFileSystem);
    for start in layout::partitions(sector).into_iter().flatten() {
        // A partition that is out of range must not hide the next one.
        match cache.get(Slot::Metadata, start) {
            Ok(sector) => {
                if let Some(layout) = Layout::parse(sector, start) {
                    return Ok(layout);
                }
            }
            Err(error) => result = Err(error.into()),
        }
    }
    result
}
