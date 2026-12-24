// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_fs::{Storage, check_offset_and_size};
use ams_results::Result;

pub const SECTOR_SIZE: usize = 0x200;

/// Splits accesses so that the storage below only sees whole sectors.
///
/// A write to a part of a sector reads the sector first. The user must make sure that nobody else
/// writes at the same time.
#[derive(Debug)]
#[doc(alias = "SectoredStorageAdapter")]
pub struct SectoredStorage<S>(pub S);

impl<S: Storage> SectoredStorage<S> {
    pub fn read(&self, mut offset: i64, mut buffer: &mut [u8]) -> Result {
        if buffer.is_empty() {
            return Ok(());
        }
        check_offset_and_size(offset, buffer.len() as i64)?;
        while !buffer.is_empty() {
            let start = (offset % SECTOR_SIZE as i64) as usize;
            let size = if start == 0 && buffer.len() >= SECTOR_SIZE {
                let size = buffer.len() - buffer.len() % SECTOR_SIZE;
                self.0.read(offset, &mut buffer[..size])?;
                size
            } else {
                let mut sector = [0; SECTOR_SIZE];
                self.0.read(offset - start as i64, &mut sector)?;
                let size = buffer.len().min(SECTOR_SIZE - start);
                buffer[..size].copy_from_slice(&sector[start..][..size]);
                size
            };
            offset += size as i64;
            buffer = &mut buffer[size..];
        }
        Ok(())
    }

    pub fn write(&self, mut offset: i64, mut buffer: &[u8]) -> Result {
        if buffer.is_empty() {
            return Ok(());
        }
        check_offset_and_size(offset, buffer.len() as i64)?;
        while !buffer.is_empty() {
            let start = (offset % SECTOR_SIZE as i64) as usize;
            let size = if start == 0 && buffer.len() >= SECTOR_SIZE {
                let size = buffer.len() - buffer.len() % SECTOR_SIZE;
                self.0.write(offset, &buffer[..size])?;
                size
            } else {
                let mut sector = [0; SECTOR_SIZE];
                self.0.read(offset - start as i64, &mut sector)?;
                let size = buffer.len().min(SECTOR_SIZE - start);
                sector[start..][..size].copy_from_slice(&buffer[..size]);
                self.0.write(offset - start as i64, &sector)?;
                size
            };
            offset += size as i64;
            buffer = &buffer[size..];
        }
        Ok(())
    }
}
