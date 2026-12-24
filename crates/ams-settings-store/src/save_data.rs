// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;
use core::ops::Range;

use ams_fs::{
    CreateOption, FileSystem, OpenMode, SaveDataFlags, SaveDataId, SaveDataSpaceId, WriteOption,
    try_buffer,
};
use ams_ncm_types::SystemProgramId;
use ams_results::{Result, fs, settings};

use crate::Console;
use crate::data::{Data, FILE_PATH, read_file};

/// The largest file, which is also the size of a new one.
#[doc(alias = "HeapMemorySize")]
pub(crate) const FILE_SIZE: usize = 512 * 1024;

/// What a system save data is and how the console makes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SystemSaveDataInfo {
    pub space_id: SaveDataSpaceId,
    pub id: SaveDataId,
    pub size: i64,
    pub journal_size: i64,
    pub flags: SaveDataFlags,
}

/// A system save data with a file of settings.
///
/// The whole file is in memory while it is open. Changes only go to the save data with
/// [`commit`](Self::commit).
pub struct SystemSaveData {
    file_system: Arc<dyn FileSystem>,
    file: Option<OpenFile>,
}

impl fmt::Debug for SystemSaveData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SystemSaveData").finish_non_exhaustive()
    }
}

#[doc(alias = "LazyFileAccessor")]
pub(crate) struct OpenFile {
    bytes: Vec<u8>,
    /// The range that is not in the save data yet.
    modified: Range<usize>,
    is_size_changed: bool,
}

impl SystemSaveData {
    /// Opens a save data, and makes sure that it has the right flags. If it is not there, `create`
    /// makes a new one.
    #[doc(alias = "Mount")]
    pub fn open(console: &impl Console, info: &SystemSaveDataInfo, create: bool) -> Result<Self> {
        console.disable_auto_save_data_creation();
        match console.save_data_flags(info.space_id, info.id) {
            Ok(flags) if flags == info.flags => {}
            Ok(_) => console.set_save_data_flags(info.space_id, info.id, info.flags)?,
            Err(_) if create => {
                console.create_system_save_data(SystemProgramId::SETTINGS, info)?;
            }
            Err(error) => return Err(error),
        }
        Ok(Self {
            file_system: console.open_system_save_data(info.space_id, info.id)?,
            file: None,
        })
    }

    /// Reads the file if it is not in memory yet.
    #[doc(alias = "OpenToRead")]
    pub(crate) fn open_file(&mut self) -> Result<&mut OpenFile> {
        if self.file.is_none() {
            let file = self.file_system.open_file(FILE_PATH, OpenMode::READ)?;
            let size = file.size()? as usize;
            if size > FILE_SIZE {
                return Err(settings::TOO_LARGE_SYSTEM_SAVE_DATA);
            }
            let mut bytes = try_buffer(size, settings::SETTINGS_ITEM_VALUE_ALLOCATION_FAILED)?;
            read_file(&*file, 0, &mut bytes)?;
            self.file = Some(OpenFile {
                bytes,
                modified: 0..0,
                is_size_changed: false,
            });
        }
        Ok(self.file.as_mut().expect("the file is open"))
    }

    /// Opens the file with its full size, and creates it if it is not there.
    #[doc(alias("Create", "OpenToWrite", "SetFileSize"))]
    pub(crate) fn open_file_to_write(&mut self) -> Result<&mut OpenFile> {
        if self.file.is_none() {
            let size = FILE_SIZE as i64;
            match self
                .file_system
                .create_file(FILE_PATH, size, CreateOption::empty())
            {
                Ok(()) | Err(fs::PATH_ALREADY_EXISTS) => {}
                Err(error) => return Err(error),
            }
        }
        let file = self.open_file()?;
        let old_size = file.bytes.len();
        if old_size != FILE_SIZE {
            file.bytes.resize(FILE_SIZE, 0);
            file.extend_modified(old_size..FILE_SIZE);
            file.is_size_changed = true;
        }
        Ok(file)
    }

    /// Writes the changes to the save data.
    #[doc(alias = "CommitSynchronously")]
    pub fn commit(&mut self) -> Result {
        let Some(file) = &mut self.file else {
            return Ok(());
        };
        if file.modified.is_empty() {
            return Ok(());
        }
        let target = self.file_system.open_file(FILE_PATH, OpenMode::WRITE)?;
        if file.is_size_changed {
            target.set_size(file.bytes.len() as i64)?;
            file.is_size_changed = false;
        }
        let offset = file.modified.start as i64;
        target.write(
            offset,
            &file.bytes[file.modified.clone()],
            WriteOption::empty(),
        )?;
        target.flush()?;
        file.modified = 0..0;
        drop(target);
        self.file_system.commit()
    }
}

impl OpenFile {
    /// Replaces bytes in memory.
    ///
    /// # Panics
    ///
    /// If the range is not in the file.
    pub(crate) fn write(&mut self, offset: usize, bytes: &[u8]) {
        let range = offset..offset + bytes.len();
        if self.bytes[range.clone()] != *bytes {
            self.bytes[range.clone()].copy_from_slice(bytes);
            self.extend_modified(range);
        }
    }

    fn extend_modified(&mut self, range: Range<usize>) {
        self.modified = match self.modified.is_empty() {
            true => range,
            false => self.modified.start.min(range.start)..self.modified.end.max(range.end),
        };
    }
}

impl Data for OpenFile {
    fn read(&mut self, offset: i64, buffer: &mut [u8]) -> Result {
        let bytes = usize::try_from(offset)
            .ok()
            .and_then(|offset| self.bytes.get(offset..)?.get(..buffer.len()))
            .ok_or(fs::OUT_OF_RANGE)?;
        buffer.copy_from_slice(bytes);
        Ok(())
    }
}
