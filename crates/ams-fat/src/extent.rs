// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use crate::chain::Cursor;
use crate::{BlockDevice, Error, File, Result, SECTOR_SIZE, Volume};

/// A part of a file that is in one piece on the device. It ends where the next
/// one starts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Extent {
    /// The first sector, counted from the start of the file.
    pub start: u32,
    /// The same sector on the device.
    pub sector: u32,
}

/// Finds the sectors of a file without the file system.
///
/// It stays valid as long as nobody changes the size of the file or deletes it.
#[derive(Clone, Copy, Debug)]
pub struct ExtentMap<'a> {
    extents: &'a [Extent],
    sector_count: u32,
}

impl<'a> ExtentMap<'a> {
    pub const EMPTY: Self = Self {
        extents: &[],
        sector_count: 0,
    };

    pub const fn extents(&self) -> &'a [Extent] {
        self.extents
    }

    /// Returns the size of the file in sectors, without an incomplete one at
    /// the end.
    pub const fn sector_count(&self) -> u32 {
        self.sector_count
    }

    /// Returns where a sector of the file is on the device and how many sectors
    /// follow each other from there, or `None` after the end of the file.
    #[doc(alias = "clmt_clust")]
    pub fn find(&self, sector: u32) -> Option<(u32, u32)> {
        if sector >= self.sector_count {
            return None;
        }
        let next = self
            .extents
            .partition_point(|extent| extent.start <= sector);
        let extent = self.extents[next.checked_sub(1)?];
        let end = self
            .extents
            .get(next)
            .map_or(self.sector_count, |next| next.start);
        Some((extent.sector + (sector - extent.start), end - sector))
    }
}

impl<D: BlockDevice> Volume<'_, D> {
    /// Finds out where a file is on the device.
    ///
    /// Changes of the file through the volume must be flushed before the result
    /// is used, and the other way around the volume does not notice changes
    /// that are made through the map.
    #[doc(alias = "f_expand_cltbl")]
    #[doc(alias = "CREATE_LINKMAP")]
    pub fn extents<'b>(
        &mut self,
        file: &File,
        mut buffer: &'b mut [Extent],
    ) -> Result<ExtentMap<'b>, D::Error> {
        self.take_extents(file, &mut buffer)
    }

    /// Like [`Self::extents`], but takes only as much from the start of the
    /// buffer as the file needs. This way several files can share one buffer.
    pub fn take_extents<'b>(
        &mut self,
        file: &File,
        buffer: &mut &'b mut [Extent],
    ) -> Result<ExtentMap<'b>, D::Error> {
        // Smaller than the volume, whose sectors have 32 bits.
        let sector_count = (file.len / SECTOR_SIZE as u64) as u32;
        let mut count = 0;
        let mut cursor = Cursor::new(file.chain);
        let mut start = 0;
        let mut next_sector = None;
        while start < sector_count {
            if start != 0 && !self.advance(file.chain, &mut cursor)? {
                return Err(Error::Corrupted);
            }
            let sector = self.layout.cluster_sector(cursor.cluster);
            if next_sector != Some(sector) {
                *buffer.get_mut(count).ok_or(Error::TooManyExtents)? = Extent { start, sector };
                count += 1;
            }
            let size = 1 << self.layout.cluster_shift;
            next_sector = Some(sector + size);
            start = start.saturating_add(size);
        }

        let (extents, rest) = core::mem::take(buffer).split_at_mut(count);
        *buffer = rest;
        Ok(ExtentMap {
            extents,
            sector_count,
        })
    }
}
