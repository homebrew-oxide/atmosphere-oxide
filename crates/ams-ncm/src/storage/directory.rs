// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Ways through the directories of a storage.

use alloc::boxed::Box;
use alloc::vec::Vec;

use ams_fs::{Directory, DirectoryEntry, DirectoryEntryType, Path, PathBuf};
use ams_results::{Result, ncm};
use bytemuck::Zeroable;

use crate::{ContentRoot, files};

/// What to do after an entry of a directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Visit {
    Continue,
    /// The visit changed the directory, so its entries have to be read again.
    ReadAgain,
}

/// Visits all entries of a directory and of the directories in it. There are `depth` levels.
#[doc(alias = "TraverseDirectory")]
pub fn traverse(
    root: &ContentRoot,
    path: Path<'_>,
    depth: usize,
    visit: &mut dyn FnMut(Path<'_>, &DirectoryEntry) -> Result<Visit>,
) -> Result {
    if depth == 0 {
        return Ok(());
    }

    'read: loop {
        let directory = root
            .file_system()?
            .open_directory(root.resolve(path)?.as_path(), files::all_entries())?;
        let mut entry = DirectoryEntry::zeroed();
        while directory.read(core::slice::from_mut(&mut entry))? != 0 {
            let mut child = path.to_buf()?;
            child.append_child(entry.name())?;
            if visit(child.as_path(), &entry)? == Visit::ReadAgain {
                continue 'read;
            }
            if entry.entry_type() == DirectoryEntryType::DIRECTORY {
                traverse(root, child.as_path(), depth - 1, visit)?;
            }
        }
        return Ok(());
    }
}

/// How many entries are read at once from the directories with the files.
const MAX_DIRECTORY_ENTRIES: usize = 0x10;

/// Goes through all files, and can stop at each of them.
#[doc(alias = "ContentIterator")]
pub struct FileIterator {
    root: ContentRoot,
    depth: usize,
    directories: Vec<(PathBuf, Box<dyn Directory>)>,
    /// The next entry is at the end.
    entries: Vec<DirectoryEntry>,
}

impl FileIterator {
    pub fn new(root: ContentRoot, path: Path<'_>, depth: usize) -> Result<Self> {
        let mut entries = Vec::new();
        entries
            .try_reserve_exact(MAX_DIRECTORY_ENTRIES)
            .map_err(|_| ncm::ALLOCATION_FAILED)?;
        let mut iterator = Self {
            root,
            depth,
            directories: Vec::new(),
            entries,
        };
        iterator.open(path.to_buf()?)?;
        Ok(iterator)
    }

    fn open(&mut self, path: PathBuf) -> Result {
        let directory = self.root.file_system()?.open_directory(
            self.root.resolve(path.as_path())?.as_path(),
            files::all_entries(),
        )?;
        self.directories.push((path, directory));
        Ok(())
    }

    /// Fills the empty list of entries. It stays empty at the end.
    fn load(&mut self) -> Result {
        while let Some((_, directory)) = self.directories.last() {
            // Directories in between can have only one entry in memory, because the files in it
            // come before its neighbours.
            let count = if self.directories.len() == self.depth {
                MAX_DIRECTORY_ENTRIES
            } else {
                1
            };
            let mut entries = core::mem::take(&mut self.entries);
            entries.resize(count, DirectoryEntry::zeroed());
            let count = directory.read(&mut entries)?;
            entries.truncate(count);
            entries.reverse();
            self.entries = entries;
            if count != 0 {
                break;
            }
            self.directories.pop();
        }
        Ok(())
    }

    #[doc(alias = "GetNext")]
    pub fn next(&mut self) -> Result<Option<DirectoryEntry>> {
        loop {
            if self.entries.is_empty() {
                self.load()?;
            }
            let Some(entry) = self.entries.pop() else {
                return Ok(None);
            };
            if entry.entry_type() == DirectoryEntryType::FILE {
                return Ok(Some(entry));
            }
            if let Some((path, _)) = self.directories.last()
                && self.directories.len() < self.depth
            {
                let mut child = path.as_path().to_buf()?;
                child.append_child(entry.name())?;
                self.open(child)?;
            }
        }
    }
}
