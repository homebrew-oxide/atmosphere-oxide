// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What an installation has to remember.

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;

use ams_fs::{CreateOption, FileSystem, OpenMode, Path, PathBuf, WriteOption, try_buffer};
use ams_ncm_types::ContentMetaKey;
use ams_results::{Error, Result, ncm};
use bytemuck::{Pod, Zeroable, bytes_of, bytes_of_mut};

use super::{InstallProgress, InstallProgressState, SystemUpdateTaskApplyInfo};
use crate::files;
use crate::meta::InstallContentMetaReader;

/// The content metas of an installation, and how far it is.
///
/// Functions with an index panic if there is no content meta with it.
#[doc(alias = "InstallTaskDataBase")]
pub trait InstallTaskData: Send {
    fn state(&self) -> (InstallProgressState, Result);

    fn system_update_task_apply_info(&self) -> SystemUpdateTaskApplyInfo;

    fn set_state(&mut self, state: InstallProgressState) -> Result;

    fn set_last_result(&mut self, result: Result) -> Result;

    fn set_system_update_task_apply_info(&mut self, info: SystemUpdateTaskApplyInfo) -> Result;

    fn push(&mut self, content_meta: &[u8]) -> Result;

    fn count(&self) -> usize;

    fn get(&self, index: usize) -> Result<Vec<u8>>;

    /// Replaces a content meta with another one of the same size.
    fn update(&mut self, index: usize, content_meta: &[u8]) -> Result;

    fn delete(&mut self, keys: &[ContentMetaKey]) -> Result;

    /// Forgets everything.
    fn cleanup(&mut self) -> Result;

    /// Returns whether there is a content meta with this ID.
    fn has(&self, id: u64) -> Result<bool> {
        for index in 0..self.count() {
            if key_of(&self.get(index)?)?.id == id {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn progress(&self) -> Result<InstallProgress> {
        let (state, last_result) = self.state();
        let mut progress = InstallProgress::new(state);
        progress.set_last_result(last_result);
        if state != InstallProgressState::NOT_PREPARED
            && state != InstallProgressState::DATA_PREPARED
        {
            for index in 0..self.count() {
                let content_meta = self.get(index)?;
                for content in InstallContentMetaReader::new(&content_meta)?.contents() {
                    progress.installed_size += content.written;
                    progress.total_size += content.size() as i64;
                }
            }
        }
        Ok(progress)
    }
}

fn key_of(content_meta: &[u8]) -> Result<ContentMetaKey> {
    Ok(InstallContentMetaReader::new(content_meta)?.key())
}

fn try_copy(data: &[u8]) -> Result<Vec<u8>> {
    let mut copy = try_buffer(data.len(), ncm::ALLOCATION_FAILED)?;
    copy.copy_from_slice(data);
    Ok(copy)
}

/// An installation that is lost with a restart.
#[derive(Clone, Debug)]
pub struct MemoryInstallTaskData {
    content_metas: Vec<Vec<u8>>,
    state: InstallProgressState,
    last_result: Result,
    apply_info: SystemUpdateTaskApplyInfo,
}

impl MemoryInstallTaskData {
    pub const fn new() -> Self {
        Self {
            content_metas: Vec::new(),
            state: InstallProgressState::NOT_PREPARED,
            last_result: Ok(()),
            apply_info: SystemUpdateTaskApplyInfo::UNKNOWN,
        }
    }
}

impl Default for MemoryInstallTaskData {
    fn default() -> Self {
        Self::new()
    }
}

impl InstallTaskData for MemoryInstallTaskData {
    fn state(&self) -> (InstallProgressState, Result) {
        (self.state, self.last_result)
    }

    fn system_update_task_apply_info(&self) -> SystemUpdateTaskApplyInfo {
        self.apply_info
    }

    fn set_state(&mut self, state: InstallProgressState) -> Result {
        self.state = state;
        Ok(())
    }

    fn set_last_result(&mut self, result: Result) -> Result {
        self.last_result = result;
        Ok(())
    }

    fn set_system_update_task_apply_info(&mut self, info: SystemUpdateTaskApplyInfo) -> Result {
        self.apply_info = info;
        Ok(())
    }

    fn push(&mut self, content_meta: &[u8]) -> Result {
        let content_meta = try_copy(content_meta)?;
        self.content_metas
            .try_reserve(1)
            .map_err(|_| ncm::ALLOCATION_FAILED)?;
        self.content_metas.push(content_meta);
        Ok(())
    }

    fn count(&self) -> usize {
        self.content_metas.len()
    }

    fn get(&self, index: usize) -> Result<Vec<u8>> {
        try_copy(&self.content_metas[index])
    }

    fn update(&mut self, index: usize, content_meta: &[u8]) -> Result {
        let old = &mut self.content_metas[index];
        if old.len() != content_meta.len() {
            return Err(ncm::BUFFER_INSUFFICIENT);
        }
        old.copy_from_slice(content_meta);
        Ok(())
    }

    fn delete(&mut self, keys: &[ContentMetaKey]) -> Result {
        for key in keys {
            let mut content_metas = self.content_metas.iter();
            if let Some(index) = content_metas.position(|data| key_of(data) == Ok(*key)) {
                self.content_metas.remove(index);
            }
        }
        Ok(())
    }

    fn cleanup(&mut self) -> Result {
        self.content_metas.clear();
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
struct Header {
    max_entries: u32,
    count: u32,
    last_data_offset: i64,
    last_result: u32,
    state: InstallProgressState,
    apply_info: SystemUpdateTaskApplyInfo,
    padding: [u8; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
#[doc(alias = "EntryInfo")]
struct Entry {
    offset: i64,
    size: i64,
}

const _: () = {
    assert!(size_of::<Header>() == 0x18);
    assert!(size_of::<Entry>() == 0x10);
};

#[doc(alias = "GetEntryInfoOffset")]
const fn entry_offset(index: u32) -> i64 {
    size_of::<Header>() as i64 + index as i64 * size_of::<Entry>() as i64
}

impl Header {
    #[doc(alias = "MakeInitialHeader")]
    const fn new(max_entries: u32) -> Self {
        Self {
            max_entries,
            count: 0,
            last_data_offset: entry_offset(max_entries),
            last_result: 0,
            state: InstallProgressState::NOT_PREPARED,
            apply_info: SystemUpdateTaskApplyInfo::UNKNOWN,
            padding: [0; 2],
        }
    }
}

/// An installation whose state is in a file. The file is only open during a change.
pub struct FileInstallTaskData {
    file_system: Arc<dyn FileSystem>,
    path: PathBuf,
    header: Header,
}

impl FileInstallTaskData {
    /// Creates a file with room for this many content metas.
    pub fn create(file_system: &dyn FileSystem, path: Path<'_>, max_entries: u32) -> Result {
        file_system.create_file(path, 0, CreateOption::empty())?;
        write(file_system, path, 0, bytes_of(&Header::new(max_entries)))
    }

    #[doc(alias = "Initialize")]
    pub fn open(file_system: Arc<dyn FileSystem>, path: Path<'_>) -> Result<Self> {
        let mut data = Self {
            file_system,
            path: path.to_buf()?,
            header: Header::zeroed(),
        };
        let mut header = Header::zeroed();
        data.read(0, bytes_of_mut(&mut header))?;
        data.header = header;
        Ok(data)
    }

    fn read(&self, offset: i64, buffer: &mut [u8]) -> Result {
        let file = self
            .file_system
            .open_file(self.path.as_path(), OpenMode::READ)?;
        files::read_exact(&*file, offset, buffer)
    }

    fn write(&self, offset: i64, data: &[u8]) -> Result {
        write(&self.file_system, self.path.as_path(), offset, data)
    }

    fn write_header(&self) -> Result {
        self.write(0, bytes_of(&self.header))
    }

    #[doc(alias = "GetEntryInfo")]
    fn entry(&self, index: usize) -> Result<Entry> {
        assert!(index < self.count());
        let mut entry = Entry::zeroed();
        self.read(entry_offset(index as u32), bytes_of_mut(&mut entry))?;
        Ok(entry)
    }
}

fn write(file_system: &dyn FileSystem, path: Path<'_>, offset: i64, data: &[u8]) -> Result {
    file_system
        .open_file(path, OpenMode::WRITE | OpenMode::ALLOW_APPEND)?
        .write(offset, data, WriteOption::FLUSH)
}

impl InstallTaskData for FileInstallTaskData {
    fn state(&self) -> (InstallProgressState, Result) {
        (self.header.state, Error::check(self.header.last_result))
    }

    fn system_update_task_apply_info(&self) -> SystemUpdateTaskApplyInfo {
        self.header.apply_info
    }

    fn set_state(&mut self, state: InstallProgressState) -> Result {
        self.header.state = state;
        self.write_header()
    }

    fn set_last_result(&mut self, result: Result) -> Result {
        self.header.last_result = Error::raw_result(result);
        self.write_header()
    }

    fn set_system_update_task_apply_info(&mut self, info: SystemUpdateTaskApplyInfo) -> Result {
        self.header.apply_info = info;
        self.write_header()
    }

    fn push(&mut self, content_meta: &[u8]) -> Result {
        if self.header.count >= self.header.max_entries {
            return Err(ncm::BUFFER_INSUFFICIENT);
        }
        let entry = Entry {
            offset: self.header.last_data_offset,
            size: content_meta.len() as i64,
        };
        self.write(entry_offset(self.header.count), bytes_of(&entry))?;
        self.write(entry.offset, content_meta)?;
        self.header.last_data_offset += entry.size;
        self.header.count += 1;
        self.write_header()
    }

    fn count(&self) -> usize {
        self.header.count as usize
    }

    fn get(&self, index: usize) -> Result<Vec<u8>> {
        let entry = self.entry(index)?;
        let size = usize::try_from(entry.size).map_err(|_| ncm::ALLOCATION_FAILED)?;
        let mut content_meta = try_buffer(size, ncm::ALLOCATION_FAILED)?;
        self.read(entry.offset, &mut content_meta)?;
        Ok(content_meta)
    }

    fn update(&mut self, index: usize, content_meta: &[u8]) -> Result {
        let entry = self.entry(index)?;
        if entry.size != content_meta.len() as i64 {
            return Err(ncm::BUFFER_INSUFFICIENT);
        }
        self.write(entry.offset, content_meta)
    }

    /// Also goes back to the start of the installation.
    fn delete(&mut self, keys: &[ContentMetaKey]) -> Result {
        let path = [self.path.as_path().as_bytes(), b".tmp"].concat();
        let path = Path::fixed(&path)?;
        Self::create(&self.file_system, path, self.header.max_entries)?;
        let mut kept = Self::open(self.file_system.clone(), path)?;
        for index in 0..self.count() {
            let content_meta = self.get(index)?;
            if !keys.contains(&key_of(&content_meta)?) {
                kept.push(&content_meta)?;
            }
        }
        self.header = kept.header;
        self.file_system.delete_file(self.path.as_path())?;
        self.file_system.rename_file(path, self.path.as_path())
    }

    fn cleanup(&mut self) -> Result {
        self.header = Header::new(self.header.max_entries);
        self.write_header()
    }
}

impl fmt::Debug for FileInstallTaskData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileInstallTaskData")
            .field("path", &self.path)
            .field("header", &self.header)
            .finish_non_exhaustive()
    }
}
