// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::cmp::Ordering;

use ams_fs::rom::RomFileSystemInformation;
use ams_fs::{DirectoryEntry as LooseEntry, DirectoryEntryType, File, OpenDirectoryMode, Storage};
use ams_results::{Result, fs};
use bytemuck::Zeroable;

use super::image::{Extent, Layout, LooseFiles, LooseNames, Origin};
use super::records::{Name, Names, NamesEnd, Records, try_vec};
use super::sort::{LinkedList, sort};
use super::table::{
    DirectoryEntry, FileEntry, NONE, TableReader, TableWriter, allocate_window, entry_size,
};
use crate::heap::BuildHeap;

/// Where the files begin in an image.
#[doc(alias = "FilePartitionOffset")]
pub const BODY_OFFSET: i64 = 0x200;

const FILE_ALIGNMENT: i64 = 0x10;

/// The index of the root directory.
const ROOT: u32 = 0;

/// An image whose files can end up in the new image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "DataSourceType")]
pub enum Image {
    /// The one that belongs to the program.
    #[doc(alias = "Storage")]
    Original,
    /// The one on the SD card.
    #[doc(alias = "File")]
    Replacement,
}

/// Where the bytes of a file are: an image and the offset in it, or a file on the SD card.
#[derive(Clone, Copy)]
struct PackedOrigin(u64);

impl PackedOrigin {
    const OFFSET_BITS: u32 = 62;
    const LOOSE: Self = Self(u64::MAX);

    fn new(image: Image, offset: i64) -> Result<Self> {
        match u64::try_from(offset) {
            Ok(offset) if offset >> Self::OFFSET_BITS == 0 => {
                Ok(Self((image as u64) << Self::OFFSET_BITS | offset))
            }
            _ => Err(fs::ROM_CORRUPTED.into()),
        }
    }

    fn get(self) -> Option<(Image, i64)> {
        let offset = (self.0 & ((1 << Self::OFFSET_BITS) - 1)) as i64;
        match self.0 >> Self::OFFSET_BITS {
            0 => Some((Image::Original, offset)),
            1 => Some((Image::Replacement, offset)),
            _ => None,
        }
    }
}

// There can be a hundred thousand files, so their size matters.
#[derive(Clone, Copy)]
#[repr(Rust, packed(4))]
#[doc(alias = "BuildFileContext")]
struct FileRecord {
    size: i64,
    origin: PackedOrigin,
    directory: u32,
    name: Name,
    /// The index of the next file, at first in any order and then in the order of the paths.
    next: u32,
    /// The entry of the next file in the same directory.
    sibling: u32,
    /// The entry of the next file with the same hash.
    hash: u32,
}

#[derive(Clone, Copy)]
#[doc(alias = "BuildDirectoryContext")]
struct DirectoryRecord {
    parent: u32,
    name: Name,
    /// The number of directories above.
    depth: u32,
    /// Like for a file.
    next: u32,
    entry_offset: u32,
    /// The entries of the first directory and of the first file in it.
    child: u32,
    file: u32,
    sibling: u32,
    /// The index of the next directory in the same slot of the [`Lookup`], and then the entry of
    /// the next one with the same hash.
    hash: u32,
}

const _: () = {
    assert!(size_of::<FileRecord>() == 36);
    assert!(size_of::<DirectoryRecord>() == 36);
};

impl DirectoryRecord {
    const fn new(parent: u32, name: Name, depth: u32) -> Self {
        Self {
            parent,
            name,
            depth,
            next: NONE,
            entry_offset: 0,
            child: NONE,
            file: NONE,
            sibling: NONE,
            hash: NONE,
        }
    }
}

#[doc(alias = "CalculatePathHash")]
fn path_hash(parent: u32, name: &[u8]) -> u32 {
    name.iter().fold(parent ^ 123_456_789, |hash, &byte| {
        hash.rotate_right(5) ^ u32::from(byte)
    })
}

/// Returns the number of buckets for the hashes of `count` entries.
#[doc(alias = "GetHashTableSize")]
fn bucket_count(count: u32) -> u32 {
    match count {
        0..3 => 3,
        3..19 => count | 1,
        _ => {
            let is_good = |count: &u32| {
                [2, 3, 5, 7, 11, 13, 17]
                    .iter()
                    .all(|prime| !count.is_multiple_of(*prime))
            };
            (count..).find(is_good).unwrap_or(u32::MAX)
        }
    }
}

/// Finds directories by their parent and name.
struct Lookup {
    slots: Vec<u32, BuildHeap>,
}

impl Lookup {
    fn new(heap: &BuildHeap) -> Result<Self> {
        let mut lookup = Self {
            slots: Vec::new_in(heap.clone()),
        };
        lookup.resize(64)?;
        Ok(lookup)
    }

    fn resize(&mut self, count: usize) -> Result {
        self.slots.clear();
        self.slots
            .try_reserve_exact(count)
            .map_err(|_| fs::ALLOCATION_MEMORY_FAILED_NEW)?;
        self.slots.resize(count, NONE);
        Ok(())
    }

    fn slot(&mut self, parent: u32, name: &[u8]) -> &mut u32 {
        let index = path_hash(parent, name) as usize % self.slots.len();
        &mut self.slots[index]
    }
}

struct Directories {
    records: Records<DirectoryRecord>,
    lookup: Lookup,
}

impl Directories {
    fn new(heap: &BuildHeap) -> Result<Self> {
        let mut directories = Self {
            records: Records::new(heap),
            lookup: Lookup::new(heap)?,
        };
        directories
            .records
            .push(DirectoryRecord::new(ROOT, Name::EMPTY, 0))?;
        Ok(directories)
    }

    /// Returns the directory with this name, and adds it if there is none.
    #[doc(alias = "AddDirectory")]
    fn find_or_add(&mut self, parent: u32, name: &[u8], names: &mut Names) -> Result<u32> {
        let mut index = *self.lookup.slot(parent, name);
        while index != NONE {
            let record = self.records.get(index);
            if record.parent == parent && names.get(record.name) == name {
                return Ok(index);
            }
            index = record.hash;
        }

        let depth = self.records.get(parent).depth + 1;
        let record = DirectoryRecord::new(parent, names.push(name)?, depth);
        let index = self.records.push(record)?;
        if self.records.len() as usize > self.lookup.slots.len() {
            self.lookup.resize(self.lookup.slots.len() * 2)?;
            for index in ROOT + 1..self.records.len() {
                self.enter(index, names);
            }
        } else {
            self.enter(index, names);
        }
        Ok(index)
    }

    fn enter(&mut self, index: u32, names: &Names) {
        let record = self.records.get(index);
        let slot = self.lookup.slot(record.parent, names.get(record.name));
        let next = core::mem::replace(slot, index);
        self.records.update(index, |record| record.hash = next);
    }
}

/// A file or directory in the order of the full paths, which are compared byte by byte.
#[derive(Clone, Copy)]
struct PathEnd {
    parent: u32,
    name: Name,
    /// There is a slash and more after the name.
    continues: bool,
}

#[doc(alias = "Comparator")]
fn compare_paths(
    mut left: PathEnd,
    mut right: PathEnd,
    directories: &Records<DirectoryRecord>,
    names: &Names,
) -> Ordering {
    let depth = |end: PathEnd| directories.get(end.parent).depth;
    let up = |end: &mut PathEnd| {
        let directory = directories.get(end.parent);
        *end = PathEnd {
            parent: directory.parent,
            name: directory.name,
            continues: true,
        };
    };

    // Go up to where the paths part.
    if left.parent != right.parent {
        let (left_depth, right_depth) = (depth(left), depth(right));
        for _ in right_depth..left_depth {
            up(&mut left);
        }
        for _ in left_depth..right_depth {
            up(&mut right);
        }
        while left.parent != right.parent {
            up(&mut left);
            up(&mut right);
        }
    }

    let (left_name, right_name) = (names.get(left.name), names.get(right.name));
    let common = left_name.len().min(right_name.len());
    let after = |end: PathEnd, name: &[u8]| match name.get(common) {
        None if end.continues => Some(b'/'),
        byte => byte.copied(),
    };
    left_name[..common]
        .cmp(&right_name[..common])
        .then_with(|| after(left, left_name).cmp(&after(right, right_name)))
        // A name in a damaged image can have a slash, but it is not the same as a directory.
        .then_with(|| left_name.len().cmp(&right_name.len()))
}

struct FileList<'a> {
    files: &'a mut Records<FileRecord>,
    directories: &'a Records<DirectoryRecord>,
    names: &'a Names,
}

impl LinkedList for FileList<'_> {
    fn next(&self, index: u32) -> u32 {
        self.files.get(index).next
    }

    fn set_next(&mut self, index: u32, next: u32) {
        self.files.update(index, |file| file.next = next);
    }

    fn compare(&self, left: u32, right: u32) -> Ordering {
        let [left, right] = [left, right].map(|index| {
            let file = self.files.get(index);
            PathEnd {
                parent: file.directory,
                name: file.name,
                continues: false,
            }
        });
        compare_paths(left, right, self.directories, self.names)
    }
}

struct DirectoryList<'a> {
    directories: &'a mut Records<DirectoryRecord>,
    names: &'a Names,
}

impl LinkedList for DirectoryList<'_> {
    fn next(&self, index: u32) -> u32 {
        self.directories.get(index).next
    }

    fn set_next(&mut self, index: u32, next: u32) {
        self.directories.update(index, |record| record.next = next);
    }

    fn compare(&self, left: u32, right: u32) -> Ordering {
        let [left, right] = [left, right].map(|index| {
            let directory = self.directories.get(index);
            PathEnd {
                parent: directory.parent,
                name: directory.name,
                continues: false,
            }
        });
        compare_paths(left, right, self.directories, self.names)
    }
}

fn align_up(offset: i64, alignment: i64) -> Result<i64> {
    let end = offset.checked_add(alignment - 1).ok_or(fs::OUT_OF_RANGE)?;
    Ok(end - end % alignment)
}

/// Hands out the places for the files of the new image, one after the other.
#[derive(Default)]
struct Placement {
    /// Where the last file ends.
    end: i64,
    /// The image of the last file, and where that file ends in it.
    previous: Option<(Image, i64)>,
}

struct Place {
    offset: i64,
    /// The bytes between this file and the one before are the same as in their image.
    continues: bool,
}

impl Placement {
    fn place(&mut self, size: i64, origin: PackedOrigin) -> Result<Place> {
        let mut place = Place {
            offset: align_up(self.end, FILE_ALIGNMENT)?,
            continues: false,
        };
        let origin = origin.get();
        if let (Some((image, origin)), Some((previous, previous_end))) = (origin, self.previous)
            && image == previous
        {
            // Files that stay together need only one extent, so keep what is between them.
            let gap = origin - previous_end;
            if gap >= place.offset - self.end {
                place = Place {
                    offset: self.end.checked_add(gap).ok_or(fs::OUT_OF_RANGE)?,
                    continues: true,
                };
            }
        }
        self.end = place.offset.checked_add(size).ok_or(fs::OUT_OF_RANGE)?;
        self.previous = match origin {
            Some((image, origin)) => {
                let end = origin.checked_add(size).ok_or(fs::OUT_OF_RANGE)?;
                Some((image, end))
            }
            None => None,
        };
        Ok(place)
    }
}

/// The sizes of the tables.
#[derive(Clone, Copy, Default)]
struct Sizes {
    directory_buckets: u32,
    directories: u32,
    file_buckets: u32,
    files: u32,
}

impl Sizes {
    fn directory_bucket_size(&self) -> i64 {
        i64::from(self.directory_buckets) * size_of::<u32>() as i64
    }

    fn file_bucket_size(&self) -> i64 {
        i64::from(self.file_buckets) * size_of::<u32>() as i64
    }

    fn total(&self) -> i64 {
        self.directory_bucket_size()
            + i64::from(self.directories)
            + self.file_bucket_size()
            + i64::from(self.files)
    }
}

/// Adds the size of an entry to the offset of the next one.
fn advance<E>(offset: &mut u32, name: &[u8]) -> Result<u32> {
    let next = u64::from(*offset) + entry_size::<E>(name.len());
    // The largest number marks the end of a list.
    let next = u32::try_from(next).ok().filter(|next| *next != NONE);
    Ok(core::mem::replace(offset, next.ok_or(fs::OUT_OF_RANGE)?))
}

/// Turns the end of what can be read of an image into `None`.
///
/// The keys for a part of an image can be missing. What is there still counts.
fn until_missing_key<T>(result: Result<T>) -> Result<Option<T>> {
    match result {
        Err(error) if error == fs::NCA_EXTERNAL_KEY_NOT_FOUND => Ok(None),
        result => result.map(Some),
    }
}

/// Collects files from the SD card and from images, and makes the tables of a new image.
///
/// If several sources have a file, the first one wins.
pub struct Builder {
    files: Records<FileRecord>,
    directories: Directories,
    names: Names,
    loose: LooseEnd,
    heap: BuildHeap,
}

/// Where the files and directories from the SD card end in the lists.
#[derive(Clone, Copy)]
struct LooseEnd {
    directories: u32,
    names: NamesEnd,
}

impl Builder {
    /// Starts with the files on the SD card.
    ///
    /// It is not an error if there is no folder for them.
    #[doc(alias = "AddSdFiles")]
    pub fn new(loose: Option<&LooseFiles>, heap: &BuildHeap) -> Result<Self> {
        let mut names = Names::new(&heap.lasting());
        let mut files = Records::new(heap);
        let mut directories = Directories::new(heap)?;
        if let Some(loose) = loose {
            add_loose_files(loose, &mut files, &mut directories, &mut names, heap)?;
        }
        Ok(Self {
            loose: LooseEnd {
                directories: directories.records.len(),
                names: names.switch_heap(heap),
            },
            files,
            directories,
            names,
            heap: heap.clone(),
        })
    }

    /// Adds the files of an image that are not there yet.
    #[doc(alias = "AddStorageFiles")]
    pub fn add_image(&mut self, storage: &dyn Storage, image: Image) -> Result {
        let mut header = RomFileSystemInformation::zeroed();
        storage.read(0, bytemuck::bytes_of_mut(&mut header))?;
        if header.size != size_of::<RomFileSystemInformation>() as i64 {
            return Err(fs::ROM_CORRUPTED.into());
        }

        let heap = &self.heap;
        let (offset, size) = (header.directory_entry_offset, header.directory_entry_size);
        let mut directory_table = TableReader::new(storage, offset, size, heap)?;
        let (offset, size) = (header.file_entry_offset, header.file_entry_size);
        let mut file_table = TableReader::new(storage, offset, size, heap)?;

        // A list in a damaged image can be a circle.
        let mut directories_left = directory_table.max_entries::<DirectoryEntry>();
        let mut files_left = file_table.max_entries::<FileEntry>();
        let count = |left: &mut usize| -> Result {
            *left = left.checked_sub(1).ok_or(fs::ROM_CORRUPTED)?;
            Ok(())
        };

        let mut pending = try_vec(16, self.heap.clone())?;
        pending.push((None, 0));
        'directories: while let Some((parent, offset)) = pending.pop() {
            let entry = match parent {
                Some(_) => directory_table.entry::<DirectoryEntry>(offset),
                None => directory_table
                    .entry_without_name(offset)
                    .map(|root| (root, &[][..])),
            };
            let Some((entry, name)) = until_missing_key(entry)? else {
                continue;
            };
            count(&mut directories_left)?;
            pending
                .try_reserve(2)
                .map_err(|_| fs::ALLOCATION_MEMORY_FAILED_NEW)?;
            let directory = match parent {
                Some(parent) => {
                    // The next directory waits until everything in this one is there. An image can
                    // have two with the same name, and the files of the first one count.
                    if entry.sibling != NONE {
                        pending.push((Some(parent), entry.sibling));
                    }
                    self.directories
                        .find_or_add(parent, name, &mut self.names)?
                }
                None => ROOT,
            };
            let mut file = entry.file;
            while file != NONE {
                let entry = until_missing_key(file_table.entry::<FileEntry>(file))?;
                let Some((entry, name)) = entry else {
                    continue 'directories;
                };
                count(&mut files_left)?;
                if entry.size < 0 {
                    return Err(fs::ROM_CORRUPTED.into());
                }
                // Upstream does not use the offset in the header, and images with another one work.
                let offset = entry.offset.checked_add(BODY_OFFSET);
                let origin = PackedOrigin::new(image, offset.ok_or(fs::ROM_CORRUPTED)?)?;
                let name = self.names.push(name)?;
                push_file(&mut self.files, directory, name, entry.size, origin)?;
                file = entry.sibling;
            }
            if entry.child != NONE {
                pending.push((Some(directory), entry.child));
            }
        }
        Ok(())
    }

    /// Writes the tables to the file that `create_metadata` makes. It gets the size of the file.
    #[doc(alias = "Build")]
    pub fn build(
        self,
        create_metadata: impl FnOnce(i64) -> Result<Box<dyn File>>,
    ) -> Result<Layout> {
        let Self {
            mut files,
            directories,
            mut names,
            loose,
            heap,
        } = self;
        // The slots for the lookup are not needed any more.
        let mut directories = directories.records;

        let mut sizes = Sizes::default();
        let first_directory = sort_directories(&mut directories, &names, &heap, &mut sizes)?;
        let first_file = sort_files(&mut files, &mut directories, &names, &heap, &mut sizes)?;
        let (body_size, extent_count) = measure(&files, first_file)?;

        let metadata = create_metadata(sizes.total())?;
        let directory_table_offset = sizes.directory_bucket_size();
        let file_bucket_offset = directory_table_offset + i64::from(sizes.directories);
        let file_table_offset = file_bucket_offset + sizes.file_bucket_size();

        write_buckets(
            &*metadata,
            file_bucket_offset,
            sizes.file_buckets,
            &heap,
            |enter| {
                let mut entry_offset = 0;
                let mut index = first_file;
                while index != NONE {
                    let file = files.get(index);
                    let name = names.get(file.name);
                    let parent = directories.get(file.directory).entry_offset;
                    let offset = advance::<FileEntry>(&mut entry_offset, name)?;
                    if let Some(next) = enter(path_hash(parent, name), offset) {
                        files.update(index, |file| file.hash = next);
                    }
                    index = file.next;
                }
                Ok(())
            },
        )?;
        write_buckets(&*metadata, 0, sizes.directory_buckets, &heap, |enter| {
            let mut index = first_directory;
            while index != NONE {
                let directory = directories.get(index);
                let parent = directories.get(directory.parent).entry_offset;
                let hash = path_hash(parent, names.get(directory.name));
                if let Some(next) = enter(hash, directory.entry_offset) {
                    directories.update(index, |directory| directory.hash = next);
                }
                index = directory.next;
            }
            Ok(())
        })?;

        let extents = write_files(
            &mut TableWriter::new(&*metadata, file_table_offset, sizes.files, &heap)?,
            (&files, first_file),
            &directories,
            &names,
            try_vec(extent_count, heap.lasting())?,
        )?;
        drop(files);
        write_directories(
            &mut TableWriter::new(&*metadata, directory_table_offset, sizes.directories, &heap)?,
            (&directories, first_directory),
            &names,
        )?;
        metadata.flush()?;

        let mut loose_directories = try_vec(loose.directories as usize, heap.lasting())?;
        loose_directories.extend((0..loose.directories).map(|index| {
            let directory = directories.get(index);
            (directory.parent, directory.name)
        }));
        drop(directories);
        names.truncate(loose.names);

        let metadata_offset = align_up(BODY_OFFSET + body_size, size_of::<u32>() as i64)?;
        let header = RomFileSystemInformation {
            size: size_of::<RomFileSystemInformation>() as i64,
            directory_bucket_offset: metadata_offset,
            directory_bucket_size: sizes.directory_bucket_size(),
            directory_entry_offset: metadata_offset + directory_table_offset,
            directory_entry_size: i64::from(sizes.directories),
            file_bucket_offset: metadata_offset + file_bucket_offset,
            file_bucket_size: sizes.file_bucket_size(),
            file_entry_offset: metadata_offset + file_table_offset,
            file_entry_size: i64::from(sizes.files),
            body_offset: BODY_OFFSET,
        };
        Ok(Layout {
            header,
            extents,
            loose: LooseNames {
                directories: loose_directories,
                names,
            },
            metadata,
            size: metadata_offset
                .checked_add(sizes.total())
                .ok_or(fs::OUT_OF_RANGE)?,
        })
    }
}

fn push_file(
    files: &mut Records<FileRecord>,
    directory: u32,
    name: Name,
    size: i64,
    origin: PackedOrigin,
) -> Result {
    let next = files.len() + 1;
    files.push(FileRecord {
        size,
        origin,
        directory,
        name,
        next,
        sibling: NONE,
        hash: NONE,
    })?;
    Ok(())
}

#[doc(alias = "VisitDirectory")]
fn add_loose_files(
    loose: &LooseFiles,
    files: &mut Records<FileRecord>,
    directories: &mut Directories,
    names: &mut Names,
    heap: &BuildHeap,
) -> Result {
    const ENTRIES_AT_ONCE: usize = 16;
    let mut entries = try_vec(ENTRIES_AT_ONCE, heap.clone())?;
    entries.resize(ENTRIES_AT_ONCE, LooseEntry::default());

    // Directories that are found on the way go to the end of the list.
    let mut index = ROOT;
    while index < directories.records.len() {
        let parent = |index| {
            let record = directories.records.get(index);
            (record.parent, record.name)
        };
        let path = loose.path(index, Name::EMPTY, names, parent)?;
        let opened = loose
            .file_system
            .open_directory(path.as_path(), OpenDirectoryMode::ALL);
        let directory = match opened {
            Err(_) if index == ROOT => return Ok(()),
            opened => opened?,
        };
        loop {
            let count = directory.read(&mut entries)?;
            if count == 0 {
                break;
            }
            for entry in &entries[..count] {
                match entry.entry_type() {
                    DirectoryEntryType::DIRECTORY => {
                        directories.find_or_add(index, entry.name(), names)?;
                    }
                    DirectoryEntryType::FILE => {
                        let name = names.push(entry.name())?;
                        push_file(files, index, name, entry.file_size, PackedOrigin::LOOSE)?;
                    }
                    _ => return Err(fs::UNEXPECTED.into()),
                }
            }
        }
        index += 1;
    }
    Ok(())
}

/// Sorts the directories, finds the place of their entries and connects them. Returns the first one.
fn sort_directories(
    directories: &mut Records<DirectoryRecord>,
    names: &Names,
    heap: &BuildHeap,
    sizes: &mut Sizes,
) -> Result<u32> {
    let count = directories.len();
    for index in 0..count {
        let next = if index + 1 == count { NONE } else { index + 1 };
        directories.update(index, |directory| directory.next = next);
    }
    let first = sort(&mut DirectoryList { directories, names }, ROOT);

    // The last directory that was found in each directory.
    let mut last_children = try_vec(count as usize, heap.clone())?;
    last_children.resize(count as usize, NONE);
    let mut end = 0;
    let mut index = first;
    while index != NONE {
        let directory = directories.get(index);
        let offset = advance::<DirectoryEntry>(&mut end, names.get(directory.name))?;
        directories.update(index, |directory| directory.entry_offset = offset);
        if index != ROOT {
            let last = &mut last_children[directory.parent as usize];
            match core::mem::replace(last, index) {
                NONE => directories.update(directory.parent, |parent| parent.child = offset),
                last => directories.update(last, |last| last.sibling = offset),
            }
        }
        index = directory.next;
    }
    sizes.directories = end;
    sizes.directory_buckets = bucket_count(count);
    Ok(first)
}

/// Sorts the files, removes those that are there twice and connects the others. Returns the first
/// one.
fn sort_files(
    files: &mut Records<FileRecord>,
    directories: &mut Records<DirectoryRecord>,
    names: &Names,
    heap: &BuildHeap,
    sizes: &mut Sizes,
) -> Result<u32> {
    sizes.file_buckets = bucket_count(0);
    if files.len() == 0 {
        return Ok(NONE);
    }
    files.update(files.len() - 1, |file| file.next = NONE);
    let mut list = FileList {
        files,
        directories,
        names,
    };
    let first = sort(&mut list, 0);

    let mut count = 0;
    let mut index = first;
    while index != NONE {
        count += 1;
        let mut next = list.next(index);
        while next != NONE && list.compare(index, next).is_eq() {
            next = list.next(next);
        }
        list.set_next(index, next);
        index = next;
    }

    // The last file that was found in each directory.
    let mut last_files = try_vec(directories.len() as usize, heap.clone())?;
    last_files.resize(directories.len() as usize, NONE);
    let mut end = 0;
    let mut index = first;
    while index != NONE {
        let file = files.get(index);
        let offset = advance::<FileEntry>(&mut end, names.get(file.name))?;
        match core::mem::replace(&mut last_files[file.directory as usize], index) {
            NONE => directories.update(file.directory, |directory| directory.file = offset),
            last => files.update(last, |last| last.sibling = offset),
        }
        index = file.next;
    }
    sizes.files = end;
    sizes.file_buckets = bucket_count(count);
    Ok(first)
}

/// Returns whether an extent starts with this file. Later files can make one longer that is empty.
fn needs_extent(file: &FileRecord, place: &Place) -> bool {
    !place.continues && (file.size > 0 || file.origin.get().is_some())
}

/// Returns the size of all files together and how many extents they need.
fn measure(files: &Records<FileRecord>, first: u32) -> Result<(i64, usize)> {
    let mut placement = Placement::default();
    let mut extents = 0;
    let mut index = first;
    while index != NONE {
        let file = files.get(index);
        let place = placement.place(file.size, file.origin)?;
        extents += usize::from(needs_extent(&file, &place));
        index = file.next;
    }
    Ok((placement.end, extents))
}

/// Writes the first entry of each bucket. `for_each` calls its argument with the hash and the offset
/// of every entry. If the result is an offset, it is the one of the next entry in the bucket.
fn write_buckets(
    metadata: &dyn File,
    offset: i64,
    count: u32,
    heap: &BuildHeap,
    mut for_each: impl FnMut(&mut dyn FnMut(u32, u32) -> Option<u32>) -> Result,
) -> Result {
    const SIZE: usize = size_of::<u32>();
    let mut window = allocate_window(count as usize * SIZE, heap)?;
    for start in (0..count as usize).step_by(window.len() / SIZE) {
        window.fill(0xFF);
        let buckets = window.as_chunks_mut::<SIZE>().0;
        for_each(&mut |hash, entry_offset| {
            let index = ((hash % count) as usize).checked_sub(start)?;
            let bucket = buckets.get_mut(index)?;
            let next = core::mem::replace(bucket, entry_offset.to_le_bytes());
            Some(u32::from_le_bytes(next))
        })?;
        let size = window.len().min((count as usize - start) * SIZE);
        let offset = offset + (start * SIZE) as i64;
        metadata.write(offset, &window[..size], ams_fs::WriteOption::empty())?;
    }
    Ok(())
}

fn write_files(
    table: &mut TableWriter<'_>,
    (files, first): (&Records<FileRecord>, u32),
    directories: &Records<DirectoryRecord>,
    names: &Names,
    mut extents: Vec<Extent, BuildHeap>,
) -> Result<Vec<Extent, BuildHeap>> {
    let mut placement = Placement::default();
    let mut index = first;
    while index != NONE {
        let file = files.get(index);
        let name = names.get(file.name);
        let place = placement.place(file.size, file.origin)?;
        let entry = FileEntry {
            parent: directories.get(file.directory).entry_offset,
            sibling: file.sibling,
            offset: place.offset,
            size: file.size,
            hash: file.hash,
            name_size: name.len() as u32,
        };
        table.write_entry(&entry, name)?;

        let start = BODY_OFFSET + place.offset;
        match extents.last_mut() {
            Some(last) if place.continues => last.size = start + file.size - last.start,
            _ if needs_extent(&file, &place) => extents.push(Extent {
                start,
                size: file.size,
                origin: match file.origin.get() {
                    Some((image, offset)) => Origin::Image(image, offset),
                    None => Origin::Loose(file.directory, file.name),
                },
            }),
            _ => {}
        }
        index = file.next;
    }
    table.flush()?;
    Ok(extents)
}

fn write_directories(
    table: &mut TableWriter<'_>,
    (directories, first): (&Records<DirectoryRecord>, u32),
    names: &Names,
) -> Result {
    let mut index = first;
    while index != NONE {
        let directory = directories.get(index);
        let name = names.get(directory.name);
        let entry = DirectoryEntry {
            parent: directories.get(directory.parent).entry_offset,
            sibling: directory.sibling,
            child: directory.child,
            file: directory.file,
            hash: directory.hash,
            name_size: name.len() as u32,
        };
        table.write_entry(&entry, name)?;
        index = directory.next;
    }
    table.flush()
}
