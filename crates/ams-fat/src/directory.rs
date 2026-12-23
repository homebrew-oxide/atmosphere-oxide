// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use bitflags::bitflags;

use crate::cache::Slot;
use crate::chain::{Chain, Cursor};
use crate::layout::{ENTRY_SIZE, get_u16, get_u32, get_u64};
use crate::name::{Fit, Name, ShortName};
use crate::volume::set_checksum;
use crate::{BlockDevice, Error, Format, Result, SECTOR_SIZE, Timestamp, Volume};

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
const MAX_SET_ENTRIES: usize = 19;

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

/// Collects the entries of a long name, which come in reverse order.
struct LongName {
    units: [u16; MAX_LONG_ENTRIES * UNITS_PER_LONG_ENTRY],
    location: Location,
    checksum: u8,
    /// The entries that are still missing.
    missing: u8,
}

/// The offsets of the units in an entry.
const LONG_ENTRY_UNITS: [usize; UNITS_PER_LONG_ENTRY] =
    [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30];
const LAST_LONG_ENTRY: u8 = 0x40;

impl LongName {
    const fn new() -> Self {
        Self {
            units: [0; _],
            location: Location::EMPTY,
            checksum: 0,
            missing: 0,
        }
    }

    fn reset(&mut self) {
        self.location = Location::EMPTY;
        self.missing = 0;
    }

    fn push(&mut self, slot: EntrySlot, entry: &Entry) {
        let mut number = entry[0];
        if number & LAST_LONG_ENTRY != 0 {
            number &= !LAST_LONG_ENTRY;
            self.reset();
            self.units.fill(0);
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
        let units = &mut self.units[usize::from(self.missing) * UNITS_PER_LONG_ENTRY..];
        for (unit, offset) in units.iter_mut().zip(LONG_ENTRY_UNITS) {
            *unit = get_u16(entry, offset);
        }
    }

    /// Returns the name if it belongs to `short`.
    fn finish(&self, short: ShortName) -> Option<Name> {
        let is_complete = self.location.count != 0 && self.missing == 0;
        (is_complete && self.checksum == short.checksum())
            .then(|| Name::from_units(&self.units))
            .flatten()
    }
}

/// The entries of one file on exFAT.
struct EntrySet {
    bytes: [u8; MAX_SET_ENTRIES * ENTRY_SIZE as usize],
    count: usize,
}

impl EntrySet {
    const fn new() -> Self {
        Self {
            bytes: [0; _],
            count: 0,
        }
    }

    fn push(&mut self, entry: &Entry) {
        self.bytes[self.count * ENTRY_SIZE as usize..][..ENTRY_SIZE as usize]
            .copy_from_slice(entry);
        self.count += 1;
    }

    fn entries(&self) -> &[Entry] {
        &self.bytes.as_chunks().0[..self.count]
    }

    fn entries_mut(&mut self) -> &mut [Entry] {
        &mut self.bytes.as_chunks_mut().0[..self.count]
    }

    fn checksum(&self) -> u16 {
        set_checksum(self.entries().as_flattened())
    }

    fn update_checksum(&mut self) {
        let checksum = self.checksum();
        self.bytes[2..4].copy_from_slice(&checksum.to_le_bytes());
    }
}

/// A name to look for, in upper case.
struct Target {
    folded: Name,
    hash: u16,
}

/// Returns the parts of a path. Empty ones do not count, so a path can start
/// and end with a separator.
fn components(path: &str) -> impl Iterator<Item = &str> {
    path.split(['/', '\\']).filter(|part| !part.is_empty())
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
        if components(path).next().is_none() {
            return Ok(self.root());
        }
        let item = self.find_path(path)?;
        self.open_item(&item)
    }

    fn open_item(&self, item: &Item) -> Result<Dir, D::Error> {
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
        let mut name = Name::EMPTY;
        let item = self.next_item(dir, &mut name)?;
        Ok(item.map(|item| DirEntry {
            metadata: item.metadata(),
            name,
        }))
    }

    /// Returns what is known about a file or directory. The root directory has
    /// no metadata.
    #[doc(alias = "f_stat")]
    pub fn metadata(&mut self, path: &str) -> Result<Metadata, D::Error> {
        Ok(self.find_path(path)?.metadata())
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

    pub(crate) fn read_slot(&mut self, slot: EntrySlot) -> Result<Entry, D::Error> {
        let sector = self.cache.get(Slot::Metadata, slot.sector)?;
        Ok(*sector[slot.offset.into()..]
            .first_chunk()
            .expect("entries are aligned"))
    }

    fn write_slot(&mut self, slot: EntrySlot, entry: &Entry) -> Result<(), D::Error> {
        let sector = self.cache.modify(Slot::Metadata, slot.sector)?;
        sector[slot.offset.into()..][..entry.len()].copy_from_slice(entry);
        Ok(())
    }

    /// Returns the next entry and stores its name.
    ///
    /// The name is not part of the result, because copies of it would take a lot
    /// of the stack.
    fn next_item(&mut self, dir: &mut Dir, name: &mut Name) -> Result<Option<Item>, D::Error> {
        if self.layout.format == Format::ExFat {
            self.next_set(dir, name)
        } else {
            self.next_short(dir, name)
        }
    }

    fn next_short(&mut self, dir: &mut Dir, name: &mut Name) -> Result<Option<Item>, D::Error> {
        let mut long = LongName::new();
        while let Some(slot) = self.next_slot(dir)? {
            let entry = self.read_slot(slot)?;
            let attributes = entry[11];
            match entry[0] {
                0 => {
                    dir.is_finished = true;
                    return Ok(None);
                }
                // Only the links to the directory itself and its parent start
                // with a dot.
                DELETED | b'.' => long.reset(),
                _ if attributes & LONG_NAME_MASK == LONG_NAME => long.push(slot, &entry),
                _ if attributes & VOLUME_ID != 0 => long.reset(),
                _ => {
                    let mut item = Item {
                        location: long.location,
                        record: Record {
                            entries: [entry, [0; 32]],
                            is_exfat: false,
                        },
                    };
                    let short = item.short_name();
                    *name = long.finish(short).unwrap_or_else(|| {
                        item.location = Location::EMPTY;
                        short.to_name()
                    });
                    item.location.push(slot);
                    return Ok(Some(item));
                }
            }
        }
        Ok(None)
    }

    fn next_set(&mut self, dir: &mut Dir, name: &mut Name) -> Result<Option<Item>, D::Error> {
        while let Some(slot) = self.next_slot(dir)? {
            let entry = self.read_slot(slot)?;
            match entry[0] {
                0 => {
                    dir.is_finished = true;
                    return Ok(None);
                }
                FILE => {}
                // Free entries and those of the file system itself.
                _ => continue,
            }

            let mut set = EntrySet::new();
            let mut location = Location::EMPTY;
            set.push(&entry);
            location.push(slot);
            let count = usize::from(entry[1]) + 1;
            if !(3..=MAX_SET_ENTRIES).contains(&count) {
                return Err(Error::Corrupted);
            }
            for _ in 1..count {
                let slot = self.next_slot(dir)?.ok_or(Error::Corrupted)?;
                set.push(&self.read_slot(slot)?);
                location.push(slot);
            }
            return parse_set(&set, location, name)
                .map(Some)
                .ok_or(Error::Corrupted);
        }
        Ok(None)
    }

    fn target(&mut self, name: &Name) -> Result<Target, D::Error> {
        let mut folded = name.clone();
        self.fold(&mut folded)?;
        let hash = folded.hash();
        Ok(Target { folded, hash })
    }

    /// Compares an entry with the target. This changes `name`.
    fn is_match(
        &mut self,
        item: &Item,
        name: &mut Name,
        target: &Target,
    ) -> Result<bool, D::Error> {
        let is_exfat = item.record.is_exfat;
        let has_same_len = name.units().len() == target.folded.units().len();
        if is_exfat && (!has_same_len || get_u16(&item.record.entries[1], 4) != target.hash) {
            return Ok(false);
        }
        if has_same_len {
            self.fold(name)?;
            if *name == target.folded {
                return Ok(true);
            }
        }
        if is_exfat {
            return Ok(false);
        }
        *name = item.short_name().to_name();
        self.fold(name)?;
        Ok(*name == target.folded)
    }

    fn find(&mut self, dir: &Dir, name: &Name) -> Result<Option<Item>, D::Error> {
        let target = self.target(name)?;
        let mut dir = *dir;
        dir.rewind();
        let mut name = Name::EMPTY;
        while let Some(item) = self.next_item(&mut dir, &mut name)? {
            if self.is_match(&item, &mut name, &target)? {
                return Ok(Some(item));
            }
        }
        Ok(None)
    }

    /// Returns the directory that contains the last part of the path, and that
    /// part.
    ///
    /// Fails if the path goes through the directory at `forbidden`.
    fn find_parent(&mut self, path: &str, forbidden: Option<u32>) -> Result<(Dir, Name), D::Error> {
        let mut dir = self.root();
        let mut parts = components(path).peekable();
        loop {
            let part = parts.next().ok_or(Error::InvalidName)?;
            let name = Name::parse(part).ok_or(Error::InvalidName)?;
            if parts.peek().is_none() {
                return Ok((dir, name));
            }
            let item = self.find(&dir, &name)?.ok_or(Error::PathNotFound)?;
            dir = self.open_item(&item)?;
            if forbidden == Some(dir.chain.first) {
                return Err(Error::InvalidName);
            }
        }
    }

    fn find_path(&mut self, path: &str) -> Result<Item, D::Error> {
        let (dir, name) = self.find_parent(path, None)?;
        self.find(&dir, &name)?.ok_or(Error::FileNotFound)
    }

    /// Finds a file, or creates an empty one if `create` is set. Also returns
    /// whether it existed before.
    pub(crate) fn find_or_create(
        &mut self,
        path: &str,
        create: bool,
    ) -> Result<(Item, bool), D::Error> {
        let (mut dir, name) = self.find_parent(path, None)?;
        if let Some(item) = self.find(&dir, &name)? {
            return Ok((item, true));
        }
        if !create {
            return Err(Error::FileNotFound);
        }
        let record = Record::new(self.layout.format, Attributes::ARCHIVE, self.time);
        let location = self.insert(&mut dir, &name, &record, None)?;
        Ok((Item { location, record }, false))
    }

    /// Creates an empty directory.
    #[doc(alias = "f_mkdir")]
    pub fn create_dir(&mut self, path: &str) -> Result<(), D::Error> {
        let (mut parent, name) = self.find_parent(path, None)?;
        if self.find(&parent, &name)?.is_some() {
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
            let parent_cluster = self.link_target(&parent);
            for (index, target) in [cluster, parent_cluster].into_iter().enumerate() {
                let mut link = record;
                link.entries[0][..11].copy_from_slice(b".          ");
                link.entries[0][index] = b'.';
                link.set_chain(Chain::linked(target));
                let offset = index as u16 * ENTRY_SIZE as u16;
                self.write_slot(EntrySlot { sector, offset }, &link.entries[0])?;
            }
        }

        if let Err(error) = self.insert(&mut parent, &name, &record, None) {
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
        let item = self.find_path(path)?;
        if item.metadata().attributes.contains(Attributes::READ_ONLY) {
            return Err(Error::AccessDenied);
        }
        if item.is_dir() {
            let mut dir = self.open_item(&item)?;
            let mut name = Name::EMPTY;
            if self.next_item(&mut dir, &mut name)?.is_some() {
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
        let item = self.find_path(from)?;
        let chain = self.item_chain(&item.record)?;
        let forbidden = item.is_dir().then_some(chain.first);
        let (mut parent, name) = self.find_parent(to, forbidden)?;
        if let Some(existing) = self.find(&parent, &name)? {
            // The new name can differ from the old one only in its case.
            if existing.location.slot(0) != item.location.slot(0) {
                return Err(Error::AlreadyExists);
            }
        }

        self.insert(&mut parent, &name, &item.record, Some(&item.location))?;
        self.remove_entries(&item.location)?;
        if item.is_dir() && !item.record.is_exfat {
            let slot = EntrySlot {
                sector: self.layout.cluster_sector(chain.first),
                offset: ENTRY_SIZE as u16,
            };
            let mut link = Record {
                entries: [self.read_slot(slot)?, [0; 32]],
                is_exfat: false,
            };
            if link.entries[0].starts_with(b"..") {
                link.set_chain(Chain::linked(self.link_target(&parent)));
                self.write_slot(slot, &link.entries[0])?;
            }
        }
        self.flush()
    }

    fn remove_entries(&mut self, location: &Location) -> Result<(), D::Error> {
        for slot in location.slots() {
            let mut entry = self.read_slot(slot)?;
            entry[0] = if self.layout.format == Format::ExFat {
                entry[0] & !IN_USE
            } else {
                DELETED
            };
            self.write_slot(slot, &entry)?;
        }
        Ok(())
    }

    /// Adds a file to a directory that does not have one with this name, except
    /// for the one at `replaced`, which the caller removes afterwards.
    fn insert(
        &mut self,
        dir: &mut Dir,
        name: &Name,
        record: &Record,
        replaced: Option<&Location>,
    ) -> Result<Location, D::Error> {
        if record.is_exfat {
            self.insert_set(dir, name, record)
        } else {
            let replaced = replaced.map(|location| location.slot(location.count - 1));
            self.insert_short(dir, name, record, replaced)
        }
    }

    fn insert_set(
        &mut self,
        dir: &mut Dir,
        name: &Name,
        record: &Record,
    ) -> Result<Location, D::Error> {
        let hash = self.target(name)?.hash;
        let mut set = EntrySet::new();
        let [mut main, mut stream] = record.entries;
        let name_entries = name.units().chunks(UNITS_PER_NAME_ENTRY);
        main[1] = 1 + name_entries.len() as u8;
        stream[3] = name.units().len() as u8;
        stream[4..6].copy_from_slice(&hash.to_le_bytes());
        set.push(&main);
        set.push(&stream);
        for units in name_entries {
            let mut entry = [0; ENTRY_SIZE as usize];
            entry[0] = FILE_NAME;
            for (bytes, unit) in entry[2..].as_chunks_mut().0.iter_mut().zip(units) {
                *bytes = unit.to_le_bytes();
            }
            set.push(&entry);
        }
        set.update_checksum();

        let location = self.find_free_slots(dir, set.count as u8)?;
        for (slot, entry) in location.slots().zip(set.entries()) {
            self.write_slot(slot, entry)?;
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
            let mut entry = self.read_slot(slot)?;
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
        let mut entries = [self.read_slot(location.slot(main))?, [0; 32]];
        if is_exfat {
            entries[1] = self.read_slot(location.slot(1))?;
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
        let mut set = EntrySet::new();
        for slot in location.slots() {
            set.push(&self.read_slot(slot)?);
        }
        set.entries_mut()[..2].copy_from_slice(&record.entries);
        set.update_checksum();
        for (slot, entry) in location.slots().zip(set.entries()).take(2) {
            self.write_slot(slot, entry)?;
        }
        Ok(())
    }
}

fn parse_set(set: &EntrySet, location: Location, name: &mut Name) -> Option<Item> {
    let entries = set.entries();
    let (main, stream) = (entries[0], entries[1]);
    let name_len = usize::from(stream[3]);
    let names = entries.get(2..2 + name_len.div_ceil(UNITS_PER_NAME_ENTRY))?;
    if get_u16(&main, 2) != set.checksum()
        || stream[0] != STREAM
        || names.iter().any(|entry| entry[0] != FILE_NAME)
    {
        return None;
    }

    let mut units = [0; crate::MAX_NAME_LEN];
    let bytes = names.iter().flat_map(|entry| entry[2..].as_chunks().0);
    for (unit, bytes) in units[..name_len].iter_mut().zip(bytes) {
        *unit = u16::from_le_bytes(*bytes);
    }
    *name = Name::from_units(&units[..name_len])?;
    Some(Item {
        location,
        record: Record {
            entries: [main, stream],
            is_exfat: true,
        },
    })
}
