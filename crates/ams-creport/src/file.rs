// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::vec::Vec;

use ams_fs::{CreateOption, File, OpenMode, WriteOption};
use ams_fs_client::{FileHandle, create_file, open_file};
use ams_results::Result;

/// A new file on the SD card. Errors lose data, but nobody hears about them.
#[doc(alias = "ScopedFile")]
pub(crate) struct ReportFile<'a> {
    file: FileHandle,
    offset: i64,
    /// Data that is not in the file yet, up to the capacity.
    cache: &'a mut Vec<u8>,
}

impl<'a> ReportFile<'a> {
    pub fn create(path: &str, cache: &'a mut Vec<u8>) -> Result<Self> {
        create_file(path, 0, CreateOption::empty())?;
        let file = open_file(path, OpenMode::WRITE | OpenMode::ALLOW_APPEND)?;
        cache.clear();
        Ok(Self {
            file,
            offset: 0,
            cache,
        })
    }

    pub fn write(&mut self, data: &[u8]) {
        let is_full = self.cache.capacity() - self.cache.len() < data.len();
        if is_full && self.write_cache().is_err() {
            return;
        }
        if data.len() <= self.cache.capacity() {
            self.cache.extend_from_slice(data);
        } else if self.write_file(data).is_ok() {
            self.offset += data.len() as i64;
        }
    }

    #[doc(alias = "TryWriteCache")]
    fn write_cache(&mut self) -> Result {
        if self.cache.is_empty() {
            return Ok(());
        }
        self.write_file(self.cache)?;
        self.offset += self.cache.len() as i64;
        self.cache.clear();
        Ok(())
    }

    fn write_file(&self, data: &[u8]) -> Result {
        self.file.write(self.offset, data, WriteOption::empty())
    }
}

impl Drop for ReportFile<'_> {
    fn drop(&mut self) {
        let _ = self.write_cache();
        let _ = self.file.flush();
    }
}
