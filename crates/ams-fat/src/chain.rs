// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Chains of clusters and their allocation.

use crate::cache::Slot;
use crate::layout::{FIRST_CLUSTER, get_u16, get_u32};
use crate::{BlockDevice, Error, Format, Result, SECTOR_SIZE, Volume};

/// The clusters of a file or directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Chain {
    /// Zero if there are none.
    pub first: u32,
    /// The number of clusters if they follow each other and the allocation
    /// table says nothing about them, which is only possible on exFAT.
    /// Otherwise zero.
    pub contiguous: u32,
}

impl Chain {
    pub const EMPTY: Self = Self::linked(0);

    pub const fn linked(first: u32) -> Self {
        Self {
            first,
            contiguous: 0,
        }
    }

    pub const fn is_empty(self) -> bool {
        self.first == 0
    }
}

/// A position in a [`Chain`] that is not empty.
///
/// It remembers one earlier cluster and replaces it at every power of two, so
/// it notices every loop in the chain.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Cursor {
    pub index: u32,
    pub cluster: u32,
    anchor: u32,
    next_anchor: u32,
}

impl Cursor {
    /// Has only zeros, so that a `static` with it does not make programs larger.
    pub const EMPTY: Self = Self {
        index: 0,
        cluster: 0,
        anchor: 0,
        next_anchor: 0,
    };

    pub const fn new(chain: Chain) -> Self {
        Self {
            index: 0,
            cluster: chain.first,
            anchor: chain.first,
            next_anchor: 1,
        }
    }
}

/// What the allocation table says about a cluster.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Link {
    Free,
    Next(u32),
    End,
}

/// Marks the last cluster. Formats with fewer bits use the lower ones.
const END: u32 = 0xFFFF_FFFF;

impl<D: BlockDevice> Volume<'_, D> {
    /// Moves to the next cluster. Returns false at the end of the chain and
    /// does not move then.
    pub(crate) fn advance(&mut self, chain: Chain, cursor: &mut Cursor) -> Result<bool, D::Error> {
        let next = if chain.contiguous != 0 {
            if cursor.index + 1 >= chain.contiguous {
                return Ok(false);
            }
            cursor.cluster + 1
        } else {
            match self.link(cursor.cluster)? {
                Link::Next(next) => next,
                Link::End => return Ok(false),
                Link::Free => return Err(Error::Corrupted),
            }
        };
        if next == cursor.anchor {
            return Err(Error::Corrupted);
        }

        cursor.index += 1;
        cursor.cluster = next;
        if cursor.index == cursor.next_anchor {
            cursor.anchor = next;
            cursor.next_anchor *= 2;
        }
        Ok(true)
    }

    /// Moves to the cluster `index`, or to the last one if there are fewer.
    /// Returns whether the cluster exists.
    pub(crate) fn seek_cluster(
        &mut self,
        chain: Chain,
        cursor: &mut Cursor,
        index: u32,
    ) -> Result<bool, D::Error> {
        if index < cursor.index {
            *cursor = Cursor::new(chain);
        }
        while cursor.index < index {
            if !self.advance(chain, cursor)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn fat_byte(&mut self, offset: u32) -> Result<u8, D::Error> {
        let sector = self.layout.fat_start + offset / SECTOR_SIZE as u32;
        Ok(self.cache.get(Slot::Metadata, sector)?[offset as usize % SECTOR_SIZE])
    }

    fn link(&mut self, cluster: u32) -> Result<Link, D::Error> {
        if !self.layout.has_cluster(cluster) {
            return Err(Error::Corrupted);
        }

        let format = self.layout.format;
        let (value, end) = match format {
            Format::Fat12 => {
                let offset = cluster + cluster / 2;
                let pair = [self.fat_byte(offset)?, self.fat_byte(offset + 1)?];
                let value = u16::from_le_bytes(pair) >> (cluster % 2 * 4);
                (u32::from(value) & 0xFFF, 0xFF8)
            }
            Format::Fat16 => {
                let (sector, offset) = self.fat_position(cluster, 2);
                let table = self.cache.get(Slot::Metadata, sector)?;
                (get_u16(table, offset).into(), 0xFFF8)
            }
            Format::Fat32 | Format::ExFat => {
                let (sector, offset) = self.fat_position(cluster, 4);
                let value = get_u32(self.cache.get(Slot::Metadata, sector)?, offset);
                if format == Format::Fat32 {
                    (value & 0x0FFF_FFFF, 0x0FFF_FFF8)
                } else {
                    (value, 0xFFFF_FFF8)
                }
            }
        };
        match value {
            0 => Ok(Link::Free),
            _ if value >= end => Ok(Link::End),
            _ if self.layout.has_cluster(value) => Ok(Link::Next(value)),
            _ => Err(Error::Corrupted),
        }
    }

    fn fat_position(&self, cluster: u32, entry_size: u32) -> (u32, usize) {
        // Sectors of the table count up to 2^25, so this cannot overflow.
        let entries = SECTOR_SIZE as u32 / entry_size;
        (
            self.layout.fat_start + cluster / entries,
            (cluster % entries * entry_size) as usize,
        )
    }

    fn set_link(&mut self, cluster: u32, value: u32) -> Result<(), D::Error> {
        match self.layout.format {
            Format::Fat12 => {
                let is_odd = cluster % 2 != 0;
                let (value, mask) = if is_odd {
                    (value << 4, 0xFFF0u16)
                } else {
                    (value, 0x0FFF)
                };
                let value = (value as u16 & mask).to_le_bytes();
                let mask = mask.to_le_bytes();
                let offset = cluster + cluster / 2;
                for (offset, (value, mask)) in (offset..).zip(value.into_iter().zip(mask)) {
                    let sector = self.layout.fat_start + offset / SECTOR_SIZE as u32;
                    let table = self.cache.modify(Slot::Metadata, sector)?;
                    let byte = &mut table[offset as usize % SECTOR_SIZE];
                    *byte = *byte & !mask | value;
                }
            }
            Format::Fat16 => {
                let (sector, offset) = self.fat_position(cluster, 2);
                let table = self.cache.modify(Slot::Metadata, sector)?;
                table[offset..][..2].copy_from_slice(&(value as u16).to_le_bytes());
            }
            Format::Fat32 | Format::ExFat => {
                let (sector, offset) = self.fat_position(cluster, 4);
                let is_fat32 = self.layout.format == Format::Fat32;
                let table = self.cache.modify(Slot::Metadata, sector)?;
                // The upper bits of FAT32 are reserved and must not change.
                let keep = if is_fat32 { 0xF000_0000 } else { 0 };
                let value = get_u32(table, offset) & keep | value & !keep;
                table[offset..][..4].copy_from_slice(&value.to_le_bytes());
            }
        }
        Ok(())
    }

    fn bitmap_position(&self, cluster: u32) -> (u32, usize, u8) {
        let bit = cluster - FIRST_CLUSTER;
        let byte = bit / 8;
        (
            self.bitmap_start + byte / SECTOR_SIZE as u32,
            byte as usize % SECTOR_SIZE,
            1 << (bit % 8),
        )
    }

    fn is_free(&mut self, cluster: u32) -> Result<bool, D::Error> {
        if self.layout.format != Format::ExFat {
            return match self.link(cluster) {
                Ok(link) => Ok(link == Link::Free),
                // Bad clusters and damaged entries are not free.
                Err(Error::Corrupted) => Ok(false),
                Err(error) => Err(error),
            };
        }
        let (sector, byte, mask) = self.bitmap_position(cluster);
        Ok(self.cache.get(Slot::Metadata, sector)?[byte] & mask == 0)
    }

    /// # Errors
    ///
    /// Fails if the bitmap says that the cluster is in the new state already.
    fn set_bitmap(&mut self, cluster: u32, is_used: bool) -> Result<(), D::Error> {
        let (sector, byte, mask) = self.bitmap_position(cluster);
        let was_used = self.cache.get(Slot::Metadata, sector)?[byte] & mask != 0;
        if was_used == is_used {
            return Err(Error::Corrupted);
        }
        self.cache.modify(Slot::Metadata, sector)?[byte] ^= mask;
        Ok(())
    }

    /// Finds free clusters that follow each other, preferably from `start` on.
    pub(crate) fn find_free(&mut self, start: u32, count: u32) -> Result<Option<u32>, D::Error> {
        let end = self.layout.end_cluster();
        let start = if self.layout.has_cluster(start) {
            start
        } else {
            FIRST_CLUSTER
        };
        let wrapped_end = end.min(start.saturating_add(count - 1));
        for (first, end) in [(start, end), (FIRST_CLUSTER, wrapped_end)] {
            let mut run = 0;
            for cluster in first..end {
                run = if self.is_free(cluster)? { run + 1 } else { 0 };
                if run == count {
                    return Ok(Some(cluster + 1 - count));
                }
            }
        }
        Ok(None)
    }

    pub(crate) fn count_free(&mut self) -> Result<u32, D::Error> {
        let mut count = 0;
        for cluster in FIRST_CLUSTER..self.layout.end_cluster() {
            count += u32::from(self.is_free(cluster)?);
        }
        Ok(count)
    }

    fn note_allocation(&mut self, first: u32, count: u32) {
        self.free_count = self.free_count.map(|free| free.saturating_sub(count));
        self.next_free = first + count;
        self.is_fs_info_dirty = true;
    }

    /// Adds a cluster after `last`, or the first one if the chain is empty.
    pub(crate) fn extend(
        &mut self,
        chain: &mut Chain,
        last: Option<Cursor>,
        clear: bool,
    ) -> Result<u32, D::Error> {
        let hint = last.map_or(self.next_free, |last| last.cluster + 1);
        let cluster = self.find_free(hint, 1)?.ok_or(Error::NoSpace)?;
        if clear {
            self.clear_cluster(cluster)?;
        }

        if self.layout.format == Format::ExFat {
            self.set_bitmap(cluster, true)?;
            match last {
                None => {
                    *chain = Chain {
                        first: cluster,
                        contiguous: 1,
                    };
                }
                Some(last) if chain.contiguous != 0 && cluster == last.cluster + 1 => {
                    chain.contiguous += 1;
                }
                Some(last) => {
                    if chain.contiguous != 0 {
                        for cluster in chain.first..last.cluster {
                            self.set_link(cluster, cluster + 1)?;
                        }
                        chain.contiguous = 0;
                    }
                    self.set_link(cluster, END)?;
                    self.set_link(last.cluster, cluster)?;
                }
            }
        } else {
            self.set_link(cluster, END)?;
            match last {
                None => chain.first = cluster,
                Some(last) => self.set_link(last.cluster, cluster)?,
            }
        }
        self.note_allocation(cluster, 1);
        Ok(cluster)
    }

    /// Allocates `count` clusters that follow each other.
    pub(crate) fn allocate_run(&mut self, count: u32) -> Result<Chain, D::Error> {
        let first = self
            .find_free(self.next_free, count)?
            .ok_or(Error::NoSpace)?;
        let last = first + count - 1;
        let is_exfat = self.layout.format == Format::ExFat;
        for cluster in first..=last {
            if is_exfat {
                self.set_bitmap(cluster, true)?;
            } else {
                self.set_link(cluster, if cluster == last { END } else { cluster + 1 })?;
            }
        }
        self.note_allocation(first, count);
        Ok(Chain {
            first,
            contiguous: if is_exfat { count } else { 0 },
        })
    }

    /// Frees all clusters after the first `keep` ones.
    pub(crate) fn shorten(&mut self, chain: &mut Chain, keep: u32) -> Result<(), D::Error> {
        if chain.is_empty() {
            return Ok(());
        }
        let Some(last_index) = keep.checked_sub(1) else {
            let old = core::mem::replace(chain, Chain::EMPTY);
            return self.free_from(old, Cursor::new(old));
        };

        let mut cursor = Cursor::new(*chain);
        if !self.seek_cluster(*chain, &mut cursor, last_index)? {
            return Err(Error::Corrupted);
        }
        let last = cursor.cluster;
        if !self.advance(*chain, &mut cursor)? {
            return Ok(());
        }
        let old = *chain;
        if chain.contiguous != 0 {
            chain.contiguous = keep;
        } else {
            self.set_link(last, END)?;
        }
        self.free_from(old, cursor)
    }

    /// Every step frees a cluster, so a loop ends at one that is free already.
    fn free_from(&mut self, chain: Chain, cursor: Cursor) -> Result<(), D::Error> {
        let mut index = cursor.index;
        let mut cluster = cursor.cluster;
        loop {
            let next = if chain.contiguous != 0 {
                index += 1;
                (index < chain.contiguous).then_some(cluster + 1)
            } else {
                match self.link(cluster)? {
                    Link::Next(next) => Some(next),
                    Link::End => None,
                    Link::Free => return Err(Error::Corrupted),
                }
            };
            if self.layout.format == Format::ExFat {
                self.set_bitmap(cluster, false)?;
            } else {
                self.set_link(cluster, 0)?;
            }
            self.free_count = self.free_count.map(|free| free + 1);
            self.is_fs_info_dirty = true;

            match next {
                Some(next) => cluster = next,
                None => return Ok(()),
            }
        }
    }

    pub(crate) fn clear_cluster(&mut self, cluster: u32) -> Result<(), D::Error> {
        let start = self.layout.cluster_sector(cluster);
        for sector in start..start + (1 << self.layout.cluster_shift) {
            self.cache.replace(Slot::Metadata, sector)?;
        }
        Ok(())
    }
}
