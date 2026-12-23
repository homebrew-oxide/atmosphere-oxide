// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use bitflags::bitflags;

use crate::cache::Slot;
use crate::chain::{Chain, Cursor};
use crate::layout::{ENTRY_SIZE, get_u16, get_u32, get_u64};
use crate::name::{Fit, Name, ShortName, rotate_add};
use crate::{BlockDevice, Error, Format, MAX_NAME_LEN, Result, SECTOR_SIZE, Timestamp, Volume};

bitflags! {
    /// The attributes of a file or directory.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Attributes: u8 {
        #[doc(alias = "AM_RDO")]
        const READ_ONLY = 0x01;
        #[doc(alias = "AM_HID")]
        const HIDDEN = 0x02;
        #[doc(alias = "AM_SYS")]
        const SYSTEM = 0x04;
        #[doc(alias = "AM_DIR")]
        const DIRECTORY = 0x10;
        /// Set by every change of a file. Atmosphère uses it to mark
        /// directories that count as one large file.
        #[doc(alias = "AM_ARC")]
        const ARCHIVE = 0x20;
    }
}

/// Marks the entry with the name of the volume.
const VOLUME_ID: u8 = 0x08;
/// The attributes of entries with a part of a long name.
const LONG_NAME: u8 = 0x0F;
const LONG_NAME_MASK: u8 = 0x3F;

const DELETED: u8 = 0xE5;
/// Entries of exFAT without this bit are free.
const IN_USE: u8 = 0x80;
const FILE: u8 = 0x85;
const STREAM: u8 = 0xC0;
const FILE_NAME: u8 = 0xC1;

/// Flags of a [`STREAM`] entry.
const ALLOCATION_POSSIBLE: u8 = 0x01;
const NO_FAT_CHAIN: u8 = 0x02;

/// The number of UTF-16 units in an entry for a long name.
const UNITS_PER_LONG_ENTRY: usize = 13;
const UNITS_PER_NAME_ENTRY: usize = 15;
const MAX_LONG_ENTRIES: usize = 20;
const MAX_SET_ENTRIES: u8 = 19;

const MAX_FAT_DIRECTORY_SIZE: u32 = 0x20_0000;
const MAX_EXFAT_DIRECTORY_SIZE: u32 = 0x1000_0000;

pub(crate) type Entry = [u8; ENTRY_SIZE as usize];

/// The position of one directory entry on the device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct EntrySlot {
    sector: u32,
    offset: u16,
}

/// The positions of all entries that belong to one file. They follow each other
/// in the directory, but not always on the device.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Location {
    sectors: [u32; 3],
    offset: u16,
    count: u8,
}

impl Location {
    const EMPTY: Self = Self {
        sectors: [0; 3],
        offset: 0,
        count: 0,
    };

    /// Adds the entry that follows the last one. There are at most
    /// [`MAX_LONG_ENTRIES`] and the main one, so three sectors are enough.
    fn push(&mut self, slot: EntrySlot) {
        if self.count == 0 {
            self.offset = slot.offset;
        }
        let position = usize::from(self.offset) + usize::from(self.count) * ENTRY_SIZE as usize;
        self.sectors[position / SECTOR_SIZE] = slot.sector;
        self.count += 1;
    }

    fn slot(&self, index: u8) -> EntrySlot {
        debug_assert!(index < self.count);
        let position = usize::from(self.offset) + usize::from(index) * ENTRY_SIZE as usize;
        EntrySlot {
            sector: self.sectors[position / SECTOR_SIZE],
            offset: (position % SECTOR_SIZE) as u16,
        }
    }

    fn slots(&self) -> impl DoubleEndedIterator<Item = EntrySlot> + use<> {
        let this = *self;
        (0..this.count).map(move |index| this.slot(index))
    }
}

/// The part of the entries that does not depend on the name: the main entry for
/// FAT, or the first two for exFAT.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Record {
    entries: [Entry; 2],
    is_exfat: bool,
}

impl Record {
    fn new(format: Format, attributes: Attributes, time: Timestamp) -> Self {
        let mut this = Self {
            entries: [[0; 32]; 2],
            is_exfat: format == Format::ExFat,
        };
        let time_bytes = time.to_raw().to_le_bytes();
        let [main, stream] = &mut this.entries;
        if this.is_exfat {
            main[0] = FILE;
            main[8..12].copy_from_slice(&time_bytes);
            main[16..20].copy_from_slice(&time_bytes);
            stream[0] = STREAM;
            stream[1] = ALLOCATION_POSSIBLE;
        } else {
            main[14..18].copy_from_slice(&time_bytes);
            main[18..20].copy_from_slice(&time_bytes[2..]);
        }
        this.set_attributes(attributes);
        this.set_modified(time);
        this
    }

    pub fn attributes(&self) -> Attributes {
        let offset = if self.is_exfat { 4 } else { 11 };
        Attributes::from_bits_truncate(self.entries[0][offset])
    }

    pub fn set_attributes(&mut self, attributes: Attributes) {
        let offset = if self.is_exfat { 4 } else { 11 };
        self.entries[0][offset] = attributes.bits();
    }

    fn modified(&self) -> Timestamp {
        let offset = if self.is_exfat { 12 } else { 22 };
        Timestamp::from_raw(get_u32(&self.entries[0], offset))
    }

    pub fn set_modified(&mut self, time: Timestamp) {
        let offset = if self.is_exfat { 12 } else { 22 };
        self.entries[0][offset..][..4].copy_from_slice(&time.to_raw().to_le_bytes());
        if self.is_exfat {
            // The parts of two seconds, and the unknown time zone.
            self.entries[0][21] = 0;
            self.entries[0][23] = 0;
        }
    }

    fn len(&self) -> u64 {
        if self.is_exfat {
            get_u64(&self.entries[1], 24)
        } else {
            get_u32(&self.entries[0], 28).into()
        }
    }

    fn valid_len(&self) -> u64 {
        if self.is_exfat {
            get_u64(&self.entries[1], 8)
        } else {
            self.len()
        }
    }

    /// Returns the size and how much of it was written.
    pub fn lens(&self) -> (u64, u64) {
        (self.len(), self.valid_len())
    }

    pub fn set_len(&mut self, len: u64, valid_len: u64) {
        if self.is_exfat {
            self.entries[1][24..32].copy_from_slice(&len.to_le_bytes());
            self.entries[1][8..16].copy_from_slice(&valid_len.to_le_bytes());
        } else {
            self.entries[0][28..32].copy_from_slice(&(len as u32).to_le_bytes());
        }
    }

    fn first_cluster(&self, format: Format) -> u32 {
        let [main, stream] = &self.entries;
        match format {
            Format::ExFat => get_u32(stream, 20),
            Format::Fat32 => u32::from(get_u16(main, 26)) | u32::from(get_u16(main, 20)) << 16,
            Format::Fat12 | Format::Fat16 => get_u16(main, 26).into(),
        }
    }

    pub fn set_chain(&mut self, chain: Chain) {
        let bytes = chain.first.to_le_bytes();
        let [main, stream] = &mut self.entries;
        if self.is_exfat {
            stream[20..24].copy_from_slice(&bytes);
            stream[1] = ALLOCATION_POSSIBLE;
            if chain.contiguous != 0 {
                stream[1] |= NO_FAT_CHAIN;
            }
        } else {
            main[26..28].copy_from_slice(&bytes[..2]);
            main[20..22].copy_from_slice(&bytes[2..]);
        }
    }
}

/// A file or directory in its parent.
#[derive(Clone, Debug)]
pub(crate) struct Item {
    pub location: Location,
    pub record: Record,
}

impl Item {
    const EMPTY: Self = Self {
        location: Location::EMPTY,
        record: Record {
            entries: [[0; 32]; 2],
            is_exfat: false,
        },
    };
}

/// The state of a search for a path. It is not on the stack, because names are
/// large.
#[derive(Debug)]
pub(crate) struct Search {
    /// The part of the path to look for.
    part: Name,
    /// The same in upper case.
    folded: Name,
    dir: Dir,
    /// The current entry and its name.
    pub item: Item,
    found: Name,
}

impl Search {
    pub const EMPTY: Self = Self {
        part: Name::EMPTY,
        folded: Name::EMPTY,
        dir: Dir {
            chain: Chain::EMPTY,
            limit: 0,
            has_len: false,
            own: None,
            cursor: Cursor::EMPTY,
            offset: 0,
            is_finished: false,
        },
        item: Item::EMPTY,
        found: Name::EMPTY,
    };
}

/// What a directory says about a file or directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "FILINFO")]
pub struct Metadata {
    pub attributes: Attributes,
    /// Zero for directories.
    #[doc(alias = "fsize")]
    pub len: u64,
    #[doc(alias = "fdate")]
    #[doc(alias = "ftime")]
    pub modified: Timestamp,
}

impl Metadata {
    pub const fn is_dir(&self) -> bool {
        self.attributes.contains(Attributes::DIRECTORY)
    }
}

/// An entry that [`Volume::read_dir`] returns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirEntry {
    #[doc(alias = "fname")]
    pub name: Name,
    pub metadata: Metadata,
}

impl Item {
    pub fn metadata(&self) -> Metadata {
        let attributes = self.record.attributes();
        Metadata {
            attributes,
            len: if attributes.contains(Attributes::DIRECTORY) {
                0
            } else {
                self.record.len()
            },
            modified: self.record.modified(),
        }
    }

    pub fn is_dir(&self) -> bool {
        self.metadata().is_dir()
    }

    /// Returns the short name for FAT.
    fn short_name(&self) -> ShortName {
        let entry = &self.record.entries[0];
        ShortName {
            bytes: *entry.first_chunk().expect("entries are larger"),
            case: entry[12],
        }
    }
}

/// An open directory.
///
/// A file that is created or deleted during the listing may or may not show up
/// in it.
#[derive(Clone, Copy, Debug)]
#[doc(alias = "DIR")]
pub struct Dir {
    chain: Chain,
    /// The size in bytes, or the largest possible one if it is not known.
    limit: u32,
    /// Whether the directory has a fixed size, so that its chain must not end
    /// earlier.
    has_len: bool,
    /// Where the entries of a directory on exFAT are, which have its size. The
    /// root directory has none.
    own: Option<Location>,
    cursor: Cursor,
    offset: u32,
    is_finished: bool,
}

impl Dir {
    /// Starts again with the first entry.
    #[doc(alias = "f_rewinddir")]
    pub fn rewind(&mut self) {
        self.cursor = Cursor::new(self.chain);
        self.offset = 0;
        self.is_finished = false;
    }
}

/// Follows the entries of a long name, which come in reverse order. The units
/// go into a [`Name`].
struct LongName {
    location: Location,
    checksum: u8,
    /// The entries that are still missing.
    missing: u8,
    /// Whether there is something after the longest possible name.
    is_too_long: bool,
}

/// The offsets of the units in an entry.
const LONG_ENTRY_UNITS: [usize; UNITS_PER_LONG_ENTRY] =
    [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30];
const LAST_LONG_ENTRY: u8 = 0x40;

impl LongName {
    const fn new() -> Self {
        Self {
            location: Location::EMPTY,
            checksum: 0,
            missing: 0,
            is_too_long: false,
        }
    }

    fn reset(&mut self) {
        self.location = Location::EMPTY;
        self.missing = 0;
    }

    fn push(&mut self, slot: EntrySlot, entry: &Entry, name: &mut Name) {
        let mut number = entry[0];
        if number & LAST_LONG_ENTRY != 0 {
            number &= !LAST_LONG_ENTRY;
            self.reset();
            name.clear();
            self.is_too_long = false;
            self.checksum = entry[13];
            self.missing = number;
        }
        if number == 0
            || usize::from(number) > MAX_LONG_ENTRIES
            || number != self.missing
            || entry[13] != self.checksum
        {
            self.reset();
            return;
        }

        self.location.push(slot);
        self.missing = number - 1;
        let start = usize::from(self.missing) * UNITS_PER_LONG_ENTRY;
        for (index, offset) in (start..).zip(LONG_ENTRY_UNITS) {
            let unit = get_u16(entry, offset);
            if !name.set_unit(index, unit) {
                self.is_too_long |= index == MAX_NAME_LEN && unit != 0;
            }
        }
    }

    /// Completes the name and returns whether it belongs to `short`.
    fn finish(&self, short: ShortName, name: &mut Name) -> bool {
        let is_complete = self.location.count != 0 && self.missing == 0;
        is_complete
            && self.checksum == short.checksum()
            && name.finish()
            && !(self.is_too_long && name.units().len() == MAX_NAME_LEN)
    }
}

/// Calculates the checksum over the entries of one file on exFAT.
#[derive(Default)]
struct SetChecksum {
    sum: u16,
    is_after_main: bool,
}

impl SetChecksum {
    fn push(&mut self, entry: &Entry) {
        let is_main = !core::mem::replace(&mut self.is_after_main, true);
        self.sum = entry
            .iter()
            .enumerate()
            // The checksum itself.
            .filter(|(index, _)| !(is_main && matches!(index, 2 | 3)))
            .fold(self.sum, |sum, (_, &byte)| rotate_add(sum, byte));
    }
}

/// Splits a path into its first part and the rest. Empty parts do not count, so
/// a path can start and end with a separator.
fn split_path(path: &str) -> (&str, &str) {
    const SEPARATORS: [char; 2] = ['/', '\\'];

    let path = path.trim_matches(SEPARATORS);
    path.split_once(SEPARATORS).unwrap_or((path, ""))
}

impl<D: BlockDevice> Volume<'_, D> {
    pub(crate) fn root(&self) -> Dir {
        let layout = &self.layout;
        let chain = Chain::linked(layout.root_cluster);
        Dir {
            chain,
            limit: match layout.format {
                Format::ExFat => MAX_EXFAT_DIRECTORY_SIZE,
                Format::Fat32 => MAX_FAT_DIRECTORY_SIZE,
                Format::Fat12 | Format::Fat16 => layout.root_size,
            },
            has_len: false,
            own: None,
            cursor: Cursor::new(chain),
            offset: 0,
            is_finished: false,
        }
    }

    /// Opens a directory. An empty path or a single separator is the root.
    #[doc(alias = "f_opendir")]
    pub fn open_dir(&mut self, path: &str) -> Result<Dir, D::Error> {
        if split_path(path).0.is_empty() {
            return Ok(self.root());
        }
        self.with_search(|this, search| {
            this.find_path(path, search)?;
            this.open_item_dir(&search.item)
        })
    }

    fn open_item_dir(&self, item: &Item) -> Result<Dir, D::Error> {
        if !item.is_dir() {
            return Err(Error::NotDirectory);
        }
        let chain = self.item_chain(&item.record)?;
        if chain.is_empty() {
            return Err(Error::Corrupted);
        }
        let is_exfat = item.record.is_exfat;
        let limit = if is_exfat {
            u32::try_from(item.record.len())
                .ok()
                .filter(|&len| len <= MAX_EXFAT_DIRECTORY_SIZE && len.is_multiple_of(ENTRY_SIZE))
                .ok_or(Error::Corrupted)?
        } else {
            MAX_FAT_DIRECTORY_SIZE
        };
        Ok(Dir {
            chain,
            limit,
            has_len: is_exfat,
            own: is_exfat.then_some(item.location),
            cursor: Cursor::new(chain),
            offset: 0,
            is_finished: false,
        })
    }

    /// Returns the clusters of a file after a check of the values that the
    /// directory has for them.
    pub(crate) fn item_chain(&self, record: &Record) -> Result<Chain, D::Error> {
        let first = record.first_cluster(self.layout.format);
        let len = record.len();
        let count = self.layout.clusters_for(len).ok_or(Error::Corrupted)?;
        if first == 0 {
            return if len == 0 {
                Ok(Chain::EMPTY)
            } else {
                Err(Error::Corrupted)
            };
        }
        if !self.layout.has_cluster(first) {
            return Err(Error::Corrupted);
        }
        if !record.is_exfat || record.entries[1][1] & NO_FAT_CHAIN == 0 {
            return Ok(Chain::linked(first));
        }
        if count > self.layout.end_cluster() - first {
            return Err(Error::Corrupted);
        }
        Ok(if count == 0 {
            Chain::EMPTY
        } else {
            Chain {
                first,
                contiguous: count,
            }
        })
    }

    /// Returns the next entry, or `None` at the end.
    ///
    /// The entries for the directory itself and for its parent are left out.
    #[doc(alias = "f_readdir")]
    pub fn read_dir(&mut self, dir: &mut Dir) -> Result<Option<DirEntry>, D::Error> {
        let mut item = Item::EMPTY;
        let mut name = Name::EMPTY;
        let is_found = self.next_item(dir, &mut item, &mut name)?;
        Ok(is_found.then(|| DirEntry {
            metadata: item.metadata(),
            name,
        }))
    }

    /// Returns what is known about a file or directory. The root directory has
    /// no metadata.
    #[doc(alias = "f_stat")]
    pub fn metadata(&mut self, path: &str) -> Result<Metadata, D::Error> {
        self.with_search(|this, search| {
            this.find_path(path, search)?;
            Ok(search.item.metadata())
        })
    }

    pub(crate) fn next_slot(&mut self, dir: &mut Dir) -> Result<Option<EntrySlot>, D::Error> {
        if dir.is_finished || dir.offset >= dir.limit {
            return Ok(None);
        }

        let start = if dir.chain.is_empty() {
            self.layout.root_start + dir.offset / SECTOR_SIZE as u32
        } else {
            let offset = dir.offset % self.layout.cluster_size();
            if offset == 0 && dir.offset != 0 && !self.advance(dir.chain, &mut dir.cursor)? {
                return if dir.has_len {
                    Err(Error::Corrupted)
                } else {
                    Ok(None)
                };
            }
            self.layout.cluster_sector(dir.cursor.cluster) + offset / SECTOR_SIZE as u32
        };
        let slot = EntrySlot {
            sector: start,
            offset: (dir.offset % SECTOR_SIZE as u32) as u16,
        };
        dir.offset += ENTRY_SIZE;
        Ok(Some(slot))
    }

    pub(crate) fn read_slot(&mut self, slot: EntrySlot) -> Result<&Entry, D::Error> {
        let sector = self.cache.get(Slot::Metadata, slot.sector)?;
        Ok(sector[slot.offset.into()..]
            .first_chunk()
            .expect("entries are aligned"))
    }

    fn write_slot(&mut self, slot: EntrySlot, entry: &Entry) -> Result<(), D::Error> {
        let sector = self.cache.modify(Slot::Metadata, slot.sector)?;
        sector[slot.offset.into()..][..entry.len()].copy_from_slice(entry);
        Ok(())
    }

    /// Stores the next entry and its name. Returns false at the end.
    fn next_item(
        &mut self,
        dir: &mut Dir,
        item: &mut Item,
        name: &mut Name,
    ) -> Result<bool, D::Error> {
        if self.layout.format == Format::ExFat {
            self.next_set(dir, item, name)
        } else {
            self.next_short(dir, item, name)
        }
    }

    fn next_short(
        &mut self,
        dir: &mut Dir,
        item: &mut Item,
        name: &mut Name,
    ) -> Result<bool, D::Error> {
        let mut long = LongName::new();
        while let Some(slot) = self.next_slot(dir)? {
            let entry = self.read_slot(slot)?;
            let attributes = entry[11];
            match entry[0] {
                0 => {
                    dir.is_finished = true;
                    return Ok(false);
                }
                // Only the links to the directory itself and its parent start
                // with a dot.
                DELETED | b'.' => long.reset(),
                _ if attributes & LONG_NAME_MASK == LONG_NAME => {
                    long.push(slot, entry, name);
                }
                _ if attributes & VOLUME_ID != 0 => long.reset(),
                _ => {
                    item.location = long.location;
                    item.record.entries = [*entry, [0; 32]];
                    item.record.is_exfat = false;
                    let short = item.short_name();
                    if !long.finish(short, name) {
                        item.location = Location::EMPTY;
                        short.store(name);
                    }
                    item.location.push(slot);
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn next_set(
        &mut self,
        dir: &mut Dir,
        item: &mut Item,
        name: &mut Name,
    ) -> Result<bool, D::Error> {
        while let Some(slot) = self.next_slot(dir)? {
            let entry = self.read_slot(slot)?;
            match entry[0] {
                0 => {
                    dir.is_finished = true;
                    return Ok(false);
                }
                FILE => {
                    item.location = Location::EMPTY;
                    item.location.push(slot);
                    item.record.entries[0] = *entry;
                    item.record.is_exfat = true;
                    self.read_set(dir, item, name)?;
                    return Ok(true);
                }
                // Free entries and those of the file system itself.
                _ => {}
            }
        }
        Ok(false)
    }

    /// Reads the entries after the main one.
    fn read_set(
        &mut self,
        dir: &mut Dir,
        item: &mut Item,
        name: &mut Name,
    ) -> Result<(), D::Error> {
        let Item { location, record } = item;
        let [main, stream] = &mut record.entries;
        if !(2..MAX_SET_ENTRIES).contains(&main[1]) {
            return Err(Error::Corrupted);
        }
        let mut checksum = SetChecksum::default();
        checksum.push(main);

        let slot = self.next_slot(dir)?.ok_or(Error::Corrupted)?;
        *stream = *self.read_slot(slot)?;
        location.push(slot);
        checksum.push(stream);
        let name_len = usize::from(stream[3]);
        let name_entries = name_len.div_ceil(UNITS_PER_NAME_ENTRY);
        let mut is_valid = stream[0] == STREAM && name_entries < usize::from(main[1]);

        name.clear();
        for i in 0..usize::from(main[1]) - 1 {
            let slot = self.next_slot(dir)?.ok_or(Error::Corrupted)?;
            let entry = self.read_slot(slot)?;
            location.push(slot);
            checksum.push(entry);
            // Others can follow after the name.
            if i < name_entries {
                is_valid &= entry[0] == FILE_NAME;
                let start = i * UNITS_PER_NAME_ENTRY;
                for (index, bytes) in (start..name_len).zip(entry[2..].as_chunks().0) {
                    name.set_unit(index, u16::from_le_bytes(*bytes));
                }
            }
        }
        if !is_valid || get_u16(main, 2) != checksum.sum || !name.finish() {
            return Err(Error::Corrupted);
        }
        Ok(())
    }

    /// Returns whether the current entry has the name to look for. This changes
    /// `found`.
    fn is_match(&mut self, search: &mut Search) -> Result<bool, D::Error> {
        let Search {
            folded,
            item,
            found,
            ..
        } = search;
        let is_exfat = item.record.is_exfat;
        let has_same_len = found.units().len() == folded.units().len();
        if is_exfat && (!has_same_len || get_u16(&item.record.entries[1], 4) != folded.hash()) {
            return Ok(false);
        }
        if has_same_len {
            self.fold(found)?;
            if found == folded {
                return Ok(true);
            }
        }
        if is_exfat {
            return Ok(false);
        }
        item.short_name().store(found);
        self.fold(found)?;
        Ok(found == folded)
    }

    /// Looks for `search.part` in `search.dir`. Stores the entry in
    /// `search.item` and returns whether there is one.
    fn find(&mut self, search: &mut Search) -> Result<bool, D::Error> {
        search.folded.clone_from(&search.part);
        self.fold(&mut search.folded)?;
        search.dir.rewind();
        while self.next_item(&mut search.dir, &mut search.item, &mut search.found)? {
            if self.is_match(search)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Stores the directory that contains the last part of the path in
    /// `search.dir`, and that part in `search.part`.
    ///
    /// Fails if the path goes through the directory at `forbidden`.
    fn find_parent(
        &mut self,
        path: &str,
        forbidden: Option<u32>,
        search: &mut Search,
    ) -> Result<(), D::Error> {
        search.dir = self.root();
        let mut rest = path;
        loop {
            let part;
            (part, rest) = split_path(rest);
            if part.is_empty() || !search.part.set(part) {
                return Err(Error::InvalidName);
            }
            if rest.is_empty() {
                return Ok(());
            }
            if !self.find(search)? {
                return Err(Error::PathNotFound);
            }
            search.dir = self.open_item_dir(&search.item)?;
            if forbidden == Some(search.dir.chain.first) {
                return Err(Error::InvalidName);
            }
        }
    }

    /// Stores the entry of a file or directory in `search.item`.
    pub(crate) fn find_path(&mut self, path: &str, search: &mut Search) -> Result<(), D::Error> {
        self.find_parent(path, None, search)?;
        if self.find(search)? {
            Ok(())
        } else {
            Err(Error::FileNotFound)
        }
    }

    /// Like [`Self::find_path`], but creates a file if there is none. Returns
    /// whether it existed before.
    pub(crate) fn find_or_create(
        &mut self,
        path: &str,
        search: &mut Search,
    ) -> Result<bool, D::Error> {
        self.find_parent(path, None, search)?;
        if self.find(search)? {
            return Ok(true);
        }
        let record = Record::new(self.layout.format, Attributes::ARCHIVE, self.time);
        let location = self.insert(search, &record, None)?;
        search.item = Item { location, record };
        Ok(false)
    }

    /// Creates an empty directory.
    #[doc(alias = "f_mkdir")]
    pub fn create_dir(&mut self, path: &str) -> Result<(), D::Error> {
        self.with_search(|this, search| this.create_dir_with(path, search))
    }

    fn create_dir_with(&mut self, path: &str, search: &mut Search) -> Result<(), D::Error> {
        self.find_parent(path, None, search)?;
        if self.find(search)? {
            return Err(Error::AlreadyExists);
        }

        let mut chain = Chain::EMPTY;
        let cluster = self.extend(&mut chain, None, true)?;
        let mut record = Record::new(self.layout.format, Attributes::DIRECTORY, self.time);
        record.set_chain(chain);
        if record.is_exfat {
            let len = self.layout.cluster_size().into();
            record.set_len(len, len);
        } else {
            let sector = self.layout.cluster_sector(cluster);
            let parent_cluster = self.link_target(&search.dir);
            for (index, target) in [cluster, parent_cluster].into_iter().enumerate() {
                let mut link = record;
                link.entries[0][..11].copy_from_slice(b".          ");
                link.entries[0][index] = b'.';
                link.set_chain(Chain::linked(target));
                let offset = index as u16 * ENTRY_SIZE as u16;
                self.write_slot(EntrySlot { sector, offset }, &link.entries[0])?;
            }
        }

        if let Err(error) = self.insert(search, &record, None) {
            self.shorten(&mut chain, 0)?;
            return Err(error);
        }
        self.flush()
    }

    /// Returns the cluster that the link to a parent directory has, which is
    /// zero for the root.
    fn link_target(&self, dir: &Dir) -> u32 {
        if dir.chain.first == self.layout.root_cluster {
            0
        } else {
            dir.chain.first
        }
    }

    /// Deletes a file or an empty directory.
    #[doc(alias = "f_unlink")]
    pub fn remove(&mut self, path: &str) -> Result<(), D::Error> {
        self.with_search(|this, search| this.remove_with(path, search))
    }

    fn remove_with(&mut self, path: &str, search: &mut Search) -> Result<(), D::Error> {
        self.find_path(path, search)?;
        let item = search.item.clone();
        if item.metadata().attributes.contains(Attributes::READ_ONLY) {
            return Err(Error::AccessDenied);
        }
        if item.is_dir() {
            search.dir = self.open_item_dir(&item)?;
            if self.next_item(&mut search.dir, &mut search.item, &mut search.found)? {
                return Err(Error::DirectoryNotEmpty);
            }
        }
        let mut chain = self.item_chain(&item.record)?;
        self.remove_entries(&item.location)?;
        self.shorten(&mut chain, 0)?;
        self.flush()
    }

    /// Renames or moves a file or directory. Nothing may exist at the new path.
    #[doc(alias = "f_rename")]
    pub fn rename(&mut self, from: &str, to: &str) -> Result<(), D::Error> {
        self.with_search(|this, search| this.rename_with(from, to, search))
    }

    fn rename_with(&mut self, from: &str, to: &str, search: &mut Search) -> Result<(), D::Error> {
        self.find_path(from, search)?;
        let item = search.item.clone();
        let chain = self.item_chain(&item.record)?;
        let forbidden = item.is_dir().then_some(chain.first);
        self.find_parent(to, forbidden, search)?;
        // The new name can differ from the old one only in its case.
        if self.find(search)? && search.item.location.slot(0) != item.location.slot(0) {
            return Err(Error::AlreadyExists);
        }

        self.insert(search, &item.record, Some(&item.location))?;
        self.remove_entries(&item.location)?;
        if item.is_dir() && !item.record.is_exfat {
            let slot = EntrySlot {
                sector: self.layout.cluster_sector(chain.first),
                offset: ENTRY_SIZE as u16,
            };
            let mut link = Record {
                entries: [*self.read_slot(slot)?, [0; 32]],
                is_exfat: false,
            };
            if link.entries[0].starts_with(b"..") {
                link.set_chain(Chain::linked(self.link_target(&search.dir)));
                self.write_slot(slot, &link.entries[0])?;
            }
        }
        self.flush()
    }

    fn remove_entries(&mut self, location: &Location) -> Result<(), D::Error> {
        for slot in location.slots() {
            let mut entry = *self.read_slot(slot)?;
            entry[0] = if self.layout.format == Format::ExFat {
                entry[0] & !IN_USE
            } else {
                DELETED
            };
            self.write_slot(slot, &entry)?;
        }
        Ok(())
    }

    /// Adds a file after [`Self::find`] did not find its name, or only at
    /// `replaced`, which the caller removes afterwards.
    fn insert(
        &mut self,
        search: &mut Search,
        record: &Record,
        replaced: Option<&Location>,
    ) -> Result<Location, D::Error> {
        if record.is_exfat {
            self.insert_set(search, record)
        } else {
            let replaced = replaced.map(|location| location.slot(location.count - 1));
            self.insert_short(&mut search.dir, &search.part, record, replaced)
        }
    }

    fn insert_set(&mut self, search: &mut Search, record: &Record) -> Result<Location, D::Error> {
        let units = search.part.units();
        let [mut main, mut stream] = record.entries;
        let name_entries = units.chunks(UNITS_PER_NAME_ENTRY).map(|units| {
            let mut entry = [0; ENTRY_SIZE as usize];
            entry[0] = FILE_NAME;
            for (bytes, unit) in entry[2..].as_chunks_mut().0.iter_mut().zip(units) {
                *bytes = unit.to_le_bytes();
            }
            entry
        });
        main[1] = 1 + name_entries.len() as u8;
        stream[3] = units.len() as u8;
        stream[4..6].copy_from_slice(&search.folded.hash().to_le_bytes());

        let mut checksum = SetChecksum::default();
        checksum.push(&main);
        checksum.push(&stream);
        name_entries.clone().for_each(|entry| checksum.push(&entry));
        main[2..4].copy_from_slice(&checksum.sum.to_le_bytes());

        let location = self.find_free_slots(&mut search.dir, main[1] + 1)?;
        let entries = [main, stream].into_iter().chain(name_entries);
        for (slot, entry) in location.slots().zip(entries) {
            self.write_slot(slot, &entry)?;
        }
        Ok(location)
    }

    fn insert_short(
        &mut self,
        dir: &mut Dir,
        name: &Name,
        record: &Record,
        replaced: Option<EntrySlot>,
    ) -> Result<Location, D::Error> {
        let (short, is_exact) = self.unique_short_name(dir, name, replaced)?;
        let long_entries = if is_exact {
            0
        } else {
            name.units().len().div_ceil(UNITS_PER_LONG_ENTRY)
        };
        let location = self.find_free_slots(dir, long_entries as u8 + 1)?;

        let checksum = short.checksum();
        for (index, slot) in location.slots().take(long_entries).enumerate() {
            let number = long_entries - index;
            let mut entry = [0; ENTRY_SIZE as usize];
            entry[0] = number as u8;
            if index == 0 {
                entry[0] |= LAST_LONG_ENTRY;
            }
            entry[11] = LONG_NAME;
            entry[13] = checksum;
            // A zero ends the name if there is room, and all ones follow.
            let units = name.units().iter().copied().chain([0]);
            let units = units.chain(core::iter::repeat(u16::MAX));
            let units = units.skip((number - 1) * UNITS_PER_LONG_ENTRY);
            for (offset, unit) in LONG_ENTRY_UNITS.into_iter().zip(units) {
                entry[offset..offset + 2].copy_from_slice(&unit.to_le_bytes());
            }
            self.write_slot(slot, &entry)?;
        }

        let mut entry = record.entries[0];
        entry[..11].copy_from_slice(&short.bytes);
        entry[12] = short.case;
        self.write_slot(location.slot(long_entries as u8), &entry)?;
        Ok(location)
    }

    /// Returns a short name and whether it is the same as the long one.
    ///
    /// The entry at `replaced` does not count as a conflict.
    fn unique_short_name(
        &mut self,
        dir: &Dir,
        name: &Name,
        replaced: Option<EntrySlot>,
    ) -> Result<(ShortName, bool), D::Error> {
        // More than the number of files that a directory can have with the same
        // hash in practice.
        const MAX_ATTEMPTS: u32 = 200;

        let (short, fit) = ShortName::new(name);
        if fit != Fit::Lossy && !self.has_short_name(dir, &short, replaced)? {
            return Ok((short, fit == Fit::Exact));
        }
        let hash = name.hash();
        for attempt in 0..MAX_ATTEMPTS {
            let mut candidate = short.with_number(hash, attempt);
            candidate.case = 0;
            if !self.has_short_name(dir, &candidate, replaced)? {
                return Ok((candidate, false));
            }
        }
        Err(Error::DirectoryFull)
    }

    fn has_short_name(
        &mut self,
        dir: &Dir,
        short: &ShortName,
        ignored: Option<EntrySlot>,
    ) -> Result<bool, D::Error> {
        let mut dir = *dir;
        dir.rewind();
        while let Some(slot) = self.next_slot(&mut dir)? {
            let entry = self.read_slot(slot)?;
            if entry[0] == 0 {
                break;
            }
            // Entries of long names have this attribute, too.
            let is_file = entry[11] & VOLUME_ID == 0;
            if is_file && entry[..11] == short.bytes && ignored != Some(slot) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Finds free entries that follow each other. Makes the directory larger if
    /// there are not enough.
    fn find_free_slots(&mut self, dir: &mut Dir, count: u8) -> Result<Location, D::Error> {
        let is_exfat = self.layout.format == Format::ExFat;
        dir.rewind();
        let mut run = Location::EMPTY;
        let mut is_after_end = false;
        while run.count < count {
            let Some(slot) = self.next_slot(dir)? else {
                self.extend_dir(dir)?;
                continue;
            };
            let first = self.read_slot(slot)?[0];
            is_after_end |= first == 0;
            let is_free = if is_exfat {
                first & IN_USE == 0
            } else {
                first == DELETED
            };
            if is_free || is_after_end {
                run.push(slot);
            } else {
                run = Location::EMPTY;
            }
        }

        // What comes after the end of a directory can be anything, but it must
        // not become a part of it.
        if is_after_end && let Some(slot) = self.next_slot(dir)? {
            let mut entry = *self.read_slot(slot)?;
            if entry[0] != 0 {
                entry[0] = 0;
                self.write_slot(slot, &entry)?;
            }
        }
        Ok(run)
    }

    /// Adds a cluster. The cursor must be at the last one.
    fn extend_dir(&mut self, dir: &mut Dir) -> Result<(), D::Error> {
        let max = if self.layout.format == Format::ExFat {
            MAX_EXFAT_DIRECTORY_SIZE
        } else {
            MAX_FAT_DIRECTORY_SIZE
        };
        if dir.chain.is_empty() || dir.offset >= max {
            return Err(Error::DirectoryFull);
        }
        self.extend(&mut dir.chain, Some(dir.cursor), true)?;
        if dir.has_len {
            dir.limit += self.layout.cluster_size();
        }
        if let Some(own) = dir.own {
            let len = dir.limit.into();
            let mut record = self.read_record(&own)?;
            record.set_chain(dir.chain);
            record.set_len(len, len);
            self.write_record(&own, &record)?;
        }
        Ok(())
    }

    pub(crate) fn read_record(&mut self, location: &Location) -> Result<Record, D::Error> {
        let is_exfat = self.layout.format == Format::ExFat;
        let main = if is_exfat { 0 } else { location.count - 1 };
        let mut entries = [*self.read_slot(location.slot(main))?, [0; 32]];
        if is_exfat {
            entries[1] = *self.read_slot(location.slot(1))?;
        }
        Ok(Record { entries, is_exfat })
    }

    /// Writes everything but the name.
    pub(crate) fn write_record(
        &mut self,
        location: &Location,
        record: &Record,
    ) -> Result<(), D::Error> {
        if !record.is_exfat {
            return self.write_slot(location.slot(location.count - 1), &record.entries[0]);
        }
        let mut checksum = SetChecksum::default();
        let [mut main, stream] = record.entries;
        checksum.push(&main);
        checksum.push(&stream);
        for slot in location.slots().skip(2) {
            checksum.push(self.read_slot(slot)?);
        }
        main[2..4].copy_from_slice(&checksum.sum.to_le_bytes());
        self.write_slot(location.slot(0), &main)?;
        self.write_slot(location.slot(1), &stream)
    }
}
