// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The SD card through the file system service.

use alloc::rc::Rc;
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::Cell;

use ams_haze::{DIRECTORY_READ_SIZE, EntryType, Error, FileSystem, OpenMode, Result, Stop};
use nx::Horizon;
use nx::services::fs::{
    self, CreateOption, DirEntryType, DirOpenMode, DirectoryEntry, Path, ReadOption, WriteOption,
};

/// The module of the results of `fsp-srv`.
const FS_MODULE: u32 = 2;

pub struct SdCard {
    file_system: Arc<fs::FileSystem<Horizon>>,
    stop: Rc<Cell<Option<Stop>>>,
    entries: Vec<DirectoryEntry>,
}

impl SdCard {
    pub fn new(file_system: Arc<fs::FileSystem<Horizon>>, stop: Rc<Cell<Option<Stop>>>) -> Self {
        Self {
            file_system,
            stop,
            entries: vec![DirectoryEntry::default(); DIRECTORY_READ_SIZE],
        }
    }

    /// After the program was asked to stop, the result of a call no longer matters.
    fn forward<V>(&self, result: nx::Result<V>) -> Result<V> {
        if let Some(stop) = self.stop.get() {
            return Err(Error::Stop(stop));
        }
        result.map_err(|error| {
            if error.module() == FS_MODULE {
                Error::Fs
            } else {
                Error::Io
            }
        })
    }
}

/// The service rejects paths that do not fit with their terminator.
fn path(bytes: &[u8]) -> Result<Path> {
    let mut path = Path::default();
    if bytes.len() >= path.0.len() {
        return Err(Error::Fs);
    }
    path.0[..bytes.len()].copy_from_slice(bytes);
    Ok(path)
}

impl FileSystem for SdCard {
    type File = fs::File<Horizon>;
    type Directory = fs::Directory<Horizon>;

    fn total_space(&mut self, at: &[u8]) -> Result<i64> {
        self.forward(self.file_system.total_space(&path(at)?))
    }

    fn free_space(&mut self, at: &[u8]) -> Result<i64> {
        self.forward(self.file_system.free_space(&path(at)?))
    }

    fn entry_type(&mut self, at: &[u8]) -> Result<EntryType> {
        let kind = self.forward(self.file_system.entry_type(&path(at)?))?;
        Ok(if kind == DirEntryType::DIR {
            EntryType::Directory
        } else {
            EntryType::File
        })
    }

    fn create_file(&mut self, at: &[u8]) -> Result<()> {
        let result = self
            .file_system
            .create_file(CreateOption::empty(), 0, &path(at)?);
        self.forward(result)
    }

    fn delete_file(&mut self, at: &[u8]) -> Result<()> {
        self.forward(self.file_system.delete_file(&path(at)?))
    }

    fn rename_file(&mut self, from: &[u8], to: &[u8]) -> Result<()> {
        self.forward(self.file_system.rename_file(&path(from)?, &path(to)?))
    }

    fn create_directory(&mut self, at: &[u8]) -> Result<()> {
        self.forward(self.file_system.create_directory(&path(at)?))
    }

    fn delete_directory_recursively(&mut self, at: &[u8]) -> Result<()> {
        self.forward(self.file_system.delete_directory_recursively(&path(at)?))
    }

    fn rename_directory(&mut self, from: &[u8], to: &[u8]) -> Result<()> {
        self.forward(self.file_system.rename_directory(&path(from)?, &path(to)?))
    }

    fn open_file(&mut self, at: &[u8], mode: OpenMode) -> Result<Self::File> {
        let mode = match mode {
            OpenMode::Read => fs::OpenMode::READ,
            OpenMode::Write => fs::OpenMode::WRITE,
            OpenMode::Append => fs::OpenMode::WRITE | fs::OpenMode::APPEND,
        };
        self.forward(self.file_system.open_file(mode, &path(at)?))
    }

    fn file_size(&mut self, file: &mut Self::File) -> Result<i64> {
        self.forward(file.size())
    }

    fn set_file_size(&mut self, file: &mut Self::File, size: i64) -> Result<()> {
        self.forward(file.set_size(size))
    }

    fn read_file(&mut self, file: &mut Self::File, offset: i64, data: &mut [u8]) -> Result<usize> {
        let read = self.forward(file.read(offset, data, ReadOption::NONE))?;
        Ok((read as usize).min(data.len()))
    }

    fn write_file(&mut self, file: &mut Self::File, offset: i64, data: &[u8]) -> Result<()> {
        self.forward(file.write(offset, data, WriteOption::NONE))
    }

    fn open_directory(&mut self, at: &[u8]) -> Result<Self::Directory> {
        let mode = DirOpenMode::READ_DIRS | DirOpenMode::READ_FILES;
        self.forward(self.file_system.open_directory(mode, &path(at)?))
    }

    fn entry_count(&mut self, directory: &mut Self::Directory) -> Result<i64> {
        self.forward(directory.entry_count())
    }

    fn read_directory(
        &mut self,
        directory: &mut Self::Directory,
        names: &mut Vec<u8>,
    ) -> Result<usize> {
        let result = directory.read(&mut self.entries);
        let count = (self.forward(result)? as usize).min(self.entries.len());
        for entry in &self.entries[..count] {
            names.extend_from_slice(entry.name.as_bytes());
            names.push(0);
        }
        Ok(count)
    }
}
