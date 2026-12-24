// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;
use core::ops::Range;

use ams_fs::{Storage, check_offset_and_size};
use ams_os::Mutex;
use ams_results::{Result, fs};

use super::forward_storage_methods;
use super::sectored::SectoredStorage;

/// The part of the partition that has the calibration data.
pub const CALIBRATION_DATA: Range<i64> = 0..0x8000;
/// Where the backup is, which nobody can read. The console stores nothing there itself.
pub const SECURE_BACKUP: Range<i64> = 0x30_0000..0x30_C000;

static ACCESS: Mutex<()> = Mutex::new(());

/// The data that clients get instead of the one of the console. Offsets count from the start of the
/// partition.
pub trait FakeCalibration: Send + Sync {
    /// Calibration data without what identifies the console.
    #[doc(alias = "ReadFromBlankCalibrationBinary")]
    fn read_blank(&self, offset: i64, buffer: &mut [u8]) -> Result;

    #[doc(alias = "WriteToBlankCalibrationBinary")]
    fn write_blank(&self, offset: i64, buffer: &[u8]) -> Result;

    #[doc(alias = "ReadFromFakeSecureBackupStorage")]
    fn read_secure_backup(&self, offset: i64, buffer: &mut [u8]) -> Result;

    #[doc(alias = "WriteToFakeSecureBackupStorage")]
    fn write_secure_backup(&self, offset: i64, buffer: &[u8]) -> Result;
}

/// The partition with the calibration data of the console.
pub struct CalibrationBinaryStorage<S, F> {
    base: SectoredStorage<S>,
    fake: F,
    is_blank: bool,
    can_write: bool,
}

/// Who has the data of an offset.
#[derive(Clone, Copy)]
enum Owner {
    Partition,
    Blank,
    SecureBackup,
}

impl<S: Storage, F: FakeCalibration> CalibrationBinaryStorage<S, F> {
    /// If `is_blank`, clients see data without what identifies the console.
    pub fn new(storage: S, fake: F, is_blank: bool, can_write: bool) -> Self {
        Self {
            base: SectoredStorage(storage),
            fake,
            is_blank,
            can_write,
        }
    }

    /// Returns who has the data at an offset, and up to where.
    fn owner(&self, offset: i64) -> (Owner, i64) {
        if CALIBRATION_DATA.contains(&offset) && self.is_blank {
            (Owner::Blank, CALIBRATION_DATA.end)
        } else if offset < SECURE_BACKUP.start {
            (Owner::Partition, SECURE_BACKUP.start)
        } else if offset < SECURE_BACKUP.end {
            (Owner::SecureBackup, SECURE_BACKUP.end)
        } else {
            (Owner::Partition, i64::MAX)
        }
    }
}

impl<S: Storage, F: FakeCalibration> Storage for CalibrationBinaryStorage<S, F> {
    fn read(&self, mut offset: i64, mut buffer: &mut [u8]) -> Result {
        if buffer.is_empty() {
            return Ok(());
        }
        let _access = ACCESS.lock();
        check_offset_and_size(offset, buffer.len() as i64)?;
        while !buffer.is_empty() {
            let (owner, end) = self.owner(offset);
            let size = (end - offset).min(buffer.len() as i64) as usize;
            let (part, rest) = buffer.split_at_mut(size);
            match owner {
                Owner::Partition => self.base.read(offset, part)?,
                Owner::Blank => self.fake.read_blank(offset, part)?,
                Owner::SecureBackup => self.fake.read_secure_backup(offset, part)?,
            }
            offset += size as i64;
            buffer = rest;
        }
        Ok(())
    }

    fn write(&self, mut offset: i64, mut buffer: &[u8]) -> Result {
        if buffer.is_empty() {
            return Ok(());
        }
        if !self.can_write {
            return Err(fs::UNSUPPORTED_OPERATION.into());
        }
        let _access = ACCESS.lock();
        check_offset_and_size(offset, buffer.len() as i64)?;
        while !buffer.is_empty() {
            let (owner, end) = self.owner(offset);
            let size = (end - offset).min(buffer.len() as i64) as usize;
            let (part, rest) = buffer.split_at(size);
            match owner {
                Owner::Partition => self.base.write(offset, part)?,
                Owner::Blank => self.fake.write_blank(offset, part)?,
                Owner::SecureBackup => self.fake.write_secure_backup(offset, part)?,
            }
            offset += size as i64;
            buffer = rest;
        }
        Ok(())
    }

    forward_storage_methods!();
}

impl<S, F> fmt::Debug for CalibrationBinaryStorage<S, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CalibrationBinaryStorage")
            .field("is_blank", &self.is_blank)
            .field("can_write", &self.can_write)
            .finish_non_exhaustive()
    }
}
