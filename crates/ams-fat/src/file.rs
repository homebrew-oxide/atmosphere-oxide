// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use bitflags::bitflags;

use crate::cache::Slot;
use crate::chain::{Chain, Cursor};
use crate::directory::{Attributes, Item, Location, Search};
use crate::{BlockDevice, Error, Format, Result, SECTOR_SIZE, Volume};

bitflags! {
    /// How to open a file. Without one of the flags for creation, the file must
    /// exist.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    #[doc(alias = "FA_OPEN_EXISTING")]
    pub struct OpenFlags: u8 {
        #[doc(alias = "FA_READ")]
        const READ = 0x01;
        #[doc(alias = "FA_WRITE")]
        const WRITE = 0x02;
        /// Creates the file and fails if it exists.
        #[doc(alias = "FA_CREATE_NEW")]
        const CREATE_NEW = 0x04;
        /// Creates the file or makes an existing one empty.
        #[doc(alias = "FA_CREATE_ALWAYS")]
        const CREATE_ALWAYS = 0x08;
        /// Creates the file if it does not exist.
        #[doc(alias = "FA_OPEN_ALWAYS")]
        const OPEN_ALWAYS = 0x10;
        /// Like [`Self::OPEN_ALWAYS`], and starts at the end of the file.
        #[doc(alias = "FA_OPEN_APPEND")]
        const APPEND = 0x30;
    }
}

/// An open file.
///
/// It does not borrow the [`Volume`], so programs can keep files next to it.
/// Use it only with the volume that it is from. While a file is open, do not
/// open it again for writing, and do not rename or delete it.
///
/// A file that was written to needs [`Volume::flush_file`] or
/// [`Volume::close`], or its new size gets lost.
#[derive(Debug)]
#[doc(alias = "FIL")]
pub struct File {
    pub(crate) chain: Chain,
    pub(crate) len: u64,
    /// What comes after this was never written and reads as zeros. FAT cannot
    /// store it, so there it is always the same as `len`.
    valid_len: u64,
    position: u64,
    cursor: Cursor,
    location: Location,
    flags: OpenFlags,
    is_dirty: bool,
}

impl File {
    /// Returns the size in bytes.
    #[doc(alias = "f_size")]
    #[expect(clippy::len_without_is_empty, reason = "a size is not a collection")]
    pub const fn len(&self) -> u64 {
        self.len
    }

    #[doc(alias = "f_tell")]
    pub const fn position(&self) -> u64 {
        self.position
    }

    /// Sets where the next access starts. This can be after the end. A write
    /// there fills the gap with zeros.
    #[doc(alias = "f_lseek")]
    #[doc(alias = "f_rewind")]
    pub const fn seek(&mut self, position: u64) {
        self.position = position;
    }

    #[doc(alias = "f_eof")]
    pub const fn is_at_end(&self) -> bool {
        self.position >= self.len
    }
}

impl Item {
    /// Checks that this is a file that can be opened with `flags`.
    fn check_access<E>(&self, flags: OpenFlags) -> Result<(), E> {
        let attributes = self.metadata().attributes;
        if attributes.contains(Attributes::DIRECTORY) {
            return Err(Error::IsDirectory);
        }
        let is_change = flags.intersects(OpenFlags::WRITE | OpenFlags::CREATE_ALWAYS);
        if is_change && attributes.contains(Attributes::READ_ONLY) {
            return Err(Error::AccessDenied);
        }
        Ok(())
    }
}

impl<D: BlockDevice> Volume<'_, D> {
    #[doc(alias = "f_open")]
    pub fn open(&mut self, path: &str, flags: OpenFlags) -> Result<File, D::Error> {
        if !flags
            .intersects(OpenFlags::CREATE_NEW | OpenFlags::CREATE_ALWAYS | OpenFlags::OPEN_ALWAYS)
        {
            return self.open_existing(path, flags);
        }

        self.with_search(|this, search| {
            let existed = this.find_or_create(path, search)?;
            let item = &mut search.item;
            if existed {
                if flags.contains(OpenFlags::CREATE_NEW) {
                    return Err(Error::AlreadyExists);
                }
                item.check_access(flags)?;
                if flags.contains(OpenFlags::CREATE_ALWAYS) {
                    this.make_empty(item)?;
                }
            }
            this.open_item(item, flags)
        })
    }

    /// Opens a file that must exist, without the flags for creation.
    ///
    /// Programs that never create files get smaller and need less of the stack
    /// with this instead of [`Self::open`].
    pub fn open_existing(&mut self, path: &str, flags: OpenFlags) -> Result<File, D::Error> {
        self.with_search(|this, search| this.open_existing_with(path, flags, search))
    }

    fn open_existing_with(
        &mut self,
        path: &str,
        flags: OpenFlags,
        search: &mut Search,
    ) -> Result<File, D::Error> {
        self.find_path(path, search)?;
        search.item.check_access(flags)?;
        self.open_item(&search.item, flags)
    }

    fn open_item(&self, item: &Item, flags: OpenFlags) -> Result<File, D::Error> {
        let chain = self.item_chain(&item.record)?;
        let (len, valid_len) = item.record.lens();
        if valid_len > len {
            return Err(Error::Corrupted);
        }
        Ok(File {
            chain,
            len,
            valid_len,
            position: if flags.contains(OpenFlags::APPEND) {
                len
            } else {
                0
            },
            cursor: Cursor::new(chain),
            location: item.location,
            flags,
            is_dirty: false,
        })
    }

    fn make_empty(&mut self, item: &mut Item) -> Result<(), D::Error> {
        let mut chain = self.item_chain(&item.record)?;
        item.record.set_len(0, 0);
        item.record.set_chain(Chain::EMPTY);
        item.record.set_attributes(Attributes::ARCHIVE);
        item.record.set_modified(self.time);
        self.write_record(&item.location, &item.record)?;
        self.shorten(&mut chain, 0)
    }

    /// Reads up to the end of the file and returns how much that was.
    #[doc(alias = "f_read")]
    pub fn read(&mut self, file: &mut File, buffer: &mut [u8]) -> Result<usize, D::Error> {
        if !file.flags.contains(OpenFlags::READ) {
            return Err(Error::AccessDenied);
        }
        let size = clamp(file.len.saturating_sub(file.position), buffer.len());
        let valid = clamp(file.valid_len.saturating_sub(file.position), size);
        let (data, zeros) = buffer[..size].split_at_mut(valid);

        let mut rest = data;
        while !rest.is_empty() {
            let offset = file.position as usize % SECTOR_SIZE;
            let whole = if offset == 0 && is_aligned::<D>(rest) {
                rest.len() / SECTOR_SIZE
            } else {
                0
            };
            let (sector, run) = self.locate(file, whole.max(1) as u32)?;
            let done = if whole != 0 {
                let size = run as usize * SECTOR_SIZE;
                self.cache.read_direct(sector, &mut rest[..size])?;
                size
            } else {
                let sector = self.cache.get(Slot::Data, sector)?;
                let size = rest.len().min(SECTOR_SIZE - offset);
                rest[..size].copy_from_slice(&sector[offset..][..size]);
                size
            };
            file.position += done as u64;
            rest = &mut rest[done..];
        }
        zeros.fill(0);
        file.position += zeros.len() as u64;
        Ok(size)
    }

    /// Fills the buffer.
    ///
    /// # Errors
    ///
    /// Returns false if the file ends before.
    pub fn read_exact(&mut self, file: &mut File, buffer: &mut [u8]) -> Result<bool, D::Error> {
        Ok(self.read(file, buffer)? == buffer.len())
    }

    /// Writes all of `data`, or as much as there is space for. After an error,
    /// the position tells how much was written.
    #[doc(alias = "f_write")]
    pub fn write(&mut self, file: &mut File, data: &[u8]) -> Result<(), D::Error> {
        if !file.flags.contains(OpenFlags::WRITE) {
            return Err(Error::AccessDenied);
        }
        let end = file.position.checked_add(data.len() as u64);
        if end.is_none_or(|end| end > self.max_len()) {
            return Err(Error::FileTooLarge);
        }
        if data.is_empty() {
            return Ok(());
        }
        // Do not fill the volume with zeros for nothing.
        if self.layout.clusters_for(file.position).is_none() {
            return Err(Error::NoSpace);
        }
        self.fill_gap(file, file.position)?;
        self.write_all(file, data.len() as u64, Some(data))
    }

    fn max_len(&self) -> u64 {
        if self.layout.format == Format::ExFat {
            u64::MAX
        } else {
            u32::MAX.into()
        }
    }

    /// Returns the number of clusters for a file of this size.
    fn clusters_for_file(&self, len: u64) -> Result<u32, D::Error> {
        if len > self.max_len() {
            return Err(Error::FileTooLarge);
        }
        self.layout.clusters_for(len).ok_or(Error::NoSpace)
    }

    /// Writes zeros from the end of the valid data to `end`.
    fn fill_gap(&mut self, file: &mut File, end: u64) -> Result<(), D::Error> {
        if end <= file.valid_len {
            return Ok(());
        }
        let position = core::mem::replace(&mut file.position, file.valid_len);
        let result = self.write_all(file, end - file.valid_len, None);
        file.position = position;
        result
    }

    /// Writes at the position. Without `data` it writes zeros.
    fn write_all(
        &mut self,
        file: &mut File,
        size: u64,
        data: Option<&[u8]>,
    ) -> Result<(), D::Error> {
        let end = file.position + size;
        let mut data = data;
        while file.position < end {
            let offset = file.position as usize % SECTOR_SIZE;
            let rest = end - file.position;
            let whole = match data {
                Some(data) if offset == 0 && is_aligned::<D>(data) => data.len() / SECTOR_SIZE,
                _ => 0,
            };
            self.allocate(file, whole.max(1))?;
            let (sector, run) = self.locate(file, whole.max(1) as u32)?;
            let done = if let (Some(data), true) = (data, whole != 0) {
                let size = run as usize * SECTOR_SIZE;
                self.cache.write_direct(sector, &data[..size])?;
                size
            } else {
                let size = clamp(rest, SECTOR_SIZE - offset);
                let sector_start = file.position - offset as u64;
                let has_old = offset != 0 || file.position + (size as u64) < file.valid_len;
                let bytes = if has_old && sector_start < file.valid_len {
                    self.cache.modify(Slot::Data, sector)?
                } else {
                    self.cache.replace(Slot::Data, sector)?
                };
                let bytes = &mut bytes[offset..][..size];
                match data {
                    Some(data) => bytes.copy_from_slice(&data[..size]),
                    None => bytes.fill(0),
                }
                size
            };
            data = data.map(|data| &data[done..]);
            file.position += done as u64;
            file.valid_len = file.valid_len.max(file.position);
            file.len = file.len.max(file.valid_len);
            file.is_dirty = true;
        }
        Ok(())
    }

    /// Makes sure that there is a cluster for the position, and if possible for
    /// all of the next `sectors`.
    fn allocate(&mut self, file: &mut File, sectors: usize) -> Result<(), D::Error> {
        let cluster_size = u64::from(self.layout.cluster_size());
        if file.chain.is_empty() {
            self.extend(&mut file.chain, None, false)?;
            file.cursor = Cursor::new(file.chain);
            file.is_dirty = true;
        }
        let index = (file.position / cluster_size) as u32;
        while !self.seek_cluster(file.chain, &mut file.cursor, index)? {
            self.extend(&mut file.chain, Some(file.cursor), false)?;
            file.is_dirty = true;
        }

        let last = file.position / SECTOR_SIZE as u64 + sectors as u64 - 1;
        let last_index = last >> self.layout.cluster_shift;
        let last_index = u32::try_from(last_index).unwrap_or(u32::MAX);
        let mut ahead = file.cursor;
        while !self.seek_cluster(file.chain, &mut ahead, last_index)? {
            match self.extend(&mut file.chain, Some(ahead), false) {
                // What fits still gets written.
                Err(Error::NoSpace) => break,
                result => result?,
            };
        }
        Ok(())
    }

    /// Returns the sector for the position and how many of the next `wanted`
    /// sectors follow each other from there.
    fn locate(&mut self, file: &mut File, wanted: u32) -> Result<(u32, u32), D::Error> {
        let cluster_size = u64::from(self.layout.cluster_size());
        let index = (file.position / cluster_size) as u32;
        if file.chain.is_empty() || !self.seek_cluster(file.chain, &mut file.cursor, index)? {
            return Err(Error::Corrupted);
        }

        let in_cluster = (file.position % cluster_size) as u32 / SECTOR_SIZE as u32;
        let sectors_per_cluster = 1 << self.layout.cluster_shift;
        let sector = self.layout.cluster_sector(file.cursor.cluster) + in_cluster;
        let mut run = sectors_per_cluster - in_cluster;
        let mut next = file.cursor;
        while run < wanted {
            let last = next.cluster;
            if !self.advance(file.chain, &mut next)? || next.cluster != last + 1 {
                break;
            }
            file.cursor = next;
            run += sectors_per_cluster;
        }
        Ok((sector, run.min(wanted)))
    }

    /// Changes the size. New space reads as zeros.
    ///
    /// The position stays the same, even if it is after the new end.
    #[doc(alias = "f_truncate")]
    pub fn set_len(&mut self, file: &mut File, len: u64) -> Result<(), D::Error> {
        if !file.flags.contains(OpenFlags::WRITE) {
            return Err(Error::AccessDenied);
        }
        let clusters = self.clusters_for_file(len)?;
        if len > file.len {
            if self.layout.format != Format::ExFat {
                return self.fill_gap(file, len);
            }
            let position = core::mem::replace(&mut file.position, len - 1);
            let result = self.allocate(file, 1);
            file.position = position;
            result?;
        } else if len < file.len {
            self.shorten(&mut file.chain, clusters)?;
            file.cursor = Cursor::new(file.chain);
            file.valid_len = file.valid_len.min(len);
        } else {
            return Ok(());
        }
        file.len = len;
        file.is_dirty = true;
        Ok(())
    }

    /// Gives an empty file space in one piece. The content is what was there
    /// before.
    #[doc(alias = "f_expand")]
    pub fn allocate_contiguous(&mut self, file: &mut File, len: u64) -> Result<(), D::Error> {
        if !file.flags.contains(OpenFlags::WRITE) || file.len != 0 || !file.chain.is_empty() {
            return Err(Error::AccessDenied);
        }
        let count = self.clusters_for_file(len)?;
        if count == 0 {
            return Ok(());
        }
        file.chain = self.allocate_run(count)?;
        file.cursor = Cursor::new(file.chain);
        file.len = len;
        file.valid_len = len;
        file.is_dirty = true;
        Ok(())
    }

    /// Writes all changes of the file and of the volume.
    #[doc(alias = "f_sync")]
    pub fn flush_file(&mut self, file: &mut File) -> Result<(), D::Error> {
        if file.is_dirty {
            let mut record = self.read_record(&file.location)?;
            record.set_len(file.len, file.valid_len);
            record.set_chain(file.chain);
            record.set_modified(self.time);
            record.set_attributes(record.attributes() | Attributes::ARCHIVE);
            self.write_record(&file.location, &record)?;
            file.is_dirty = false;
        }
        self.flush()
    }

    #[doc(alias = "f_close")]
    pub fn close(&mut self, mut file: File) -> Result<(), D::Error> {
        if file.is_dirty {
            self.flush_file(&mut file)?;
        }
        Ok(())
    }
}

fn clamp(value: u64, max: usize) -> usize {
    usize::try_from(value).map_or(max, |value| value.min(max))
}

fn is_aligned<D: BlockDevice>(buffer: &[u8]) -> bool {
    buffer.as_ptr().addr().is_multiple_of(D::BUFFER_ALIGNMENT)
}
