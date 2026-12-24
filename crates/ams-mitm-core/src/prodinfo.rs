// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The calibration data of the console, which are unique and must never get lost.
//!
//! The user can hide them from programs, who then get data without the secrets. Writes only go to
//! the console if the user allows them and there is an encrypted copy next to the original. Where
//! that copy is, programs only see noise.

use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::{format, vec};

use ams_crypto::{Aes128, Ctr, clear, sha256};
use ams_diag::log;
use ams_fs::{File, FileSystem, ReadOption, WriteOption, check_access_range};
use ams_os::{Mutex, expect_success};
use ams_results::Result;
use ams_spl::KeySource;

use crate::calibration::{CalibrationInfo, is_hash_of};
use crate::{Console, sd_card};

/// The size of the calibration data.
#[doc(alias = "CalibrationBinarySize")]
pub const CALIBRATION_BINARY_SIZE: i64 = CalibrationInfo::SIZE as i64;

/// Where the encrypted copy is in the partition with the calibration data.
#[doc(alias = "SecureCalibrationInfoBackupOffset")]
pub const SECURE_BACKUP_OFFSET: i64 = 3 << 20;

#[doc(alias = "SecureCalibrationBinaryBackupSize")]
pub const SECURE_BACKUP_SIZE: i64 = 0xC000;

const HASH_SIZE: usize = 0x20;

/// Encrypts or decrypts the copy with a key that only this console has.
fn apply_backup_key(console: &dyn Console, backup: &mut [u8]) {
    const SOURCE: KeySource = KeySource(*b"|-AMS-CAL0-KEY-|");
    let access_key = expect_success(console.generate_aes_kek(&SOURCE, 0, 1));
    let mut key = expect_success(console.generate_aes_key(&access_key, &SOURCE));
    Ctr::new(Aes128::new(&key.0), &[0; 0x10]).apply(backup);
    clear(&mut key.0);
}

/// Reads the copy on the console. Returns nothing if there is none or if it is damaged.
#[doc(alias = "ReadStorageSecureCalibrationBinaryBackup")]
fn read_secure_backup(console: &dyn Console) -> Option<CalibrationInfo> {
    let mut backup = vec![0; SECURE_BACKUP_SIZE as usize];
    let storage = expect_success(console.open_calibration_binary());
    expect_success(storage.read(SECURE_BACKUP_OFFSET, &mut backup));
    apply_backup_key(console, &mut backup);

    let (bytes, rest) = backup.split_at(CalibrationInfo::SIZE);
    let mut info = CalibrationInfo::new();
    info.as_bytes_mut().copy_from_slice(bytes);
    let is_valid = is_hash_of(&rest[..HASH_SIZE], bytes) && info.is_valid_for(console.device_id());
    clear(&mut backup);
    is_valid.then_some(info)
}

#[doc(alias = "WriteStorageSecureCalibrationBinaryBackup")]
fn write_secure_backup(console: &dyn Console, info: &CalibrationInfo) {
    let mut backup = vec![0; SECURE_BACKUP_SIZE as usize];
    let (bytes, rest) = backup.split_at_mut(CalibrationInfo::SIZE);
    bytes.copy_from_slice(info.as_bytes());
    rest[..HASH_SIZE].copy_from_slice(&sha256(bytes));
    apply_backup_key(console, &mut backup);
    let storage = expect_success(console.open_calibration_binary());
    expect_success(storage.write(SECURE_BACKUP_OFFSET, &backup));
}

fn serial_number(info: &CalibrationInfo) -> String {
    String::from_utf8_lossy(info.serial_number()).into_owned()
}

fn short_hash(info: &CalibrationInfo) -> String {
    let [a, b, c, d, ..] = sha256(info.as_bytes());
    format!("{a:02X}{b:02X}{c:02X}{d:02X}")
}

/// Returns the name of the file for a copy of the data.
#[doc(alias = "GetBackupFileName")]
fn backup_name(info: &CalibrationInfo, device_id: u64) -> String {
    if info.is_valid_for(device_id) {
        return format!("{}_PRODINFO.bin", serial_number(info));
    }
    let owner = match info.is_valid() {
        true if info.is_blank() => "BLANK".to_owned(),
        true => serial_number(info),
        false => "INVALID".to_owned(),
    };
    format!("{owner}_PRODINFO_{}.bin", short_hash(info))
}

fn has_contents(file: &dyn File, expected: &[u8]) -> Result<bool> {
    let mut contents = vec![0; expected.len()];
    let size = file.read(0, &mut contents, ReadOption::empty())?;
    let is_same = contents[..size] == *expected;
    clear(&mut contents);
    Ok(is_same)
}

/// Writes a copy to the SD card if it is not there yet, and returns the open file.
#[doc(alias = "SaveProdInfoBackup")]
fn save_backup(
    file_system: &dyn FileSystem,
    info: &CalibrationInfo,
    device_id: u64,
) -> Result<Box<dyn File>> {
    let name = backup_name(info, device_id);
    let path = sd_card::atmosphere_path(format_args!("automatic_backups/{name}"))?;
    let file = sd_card::create_and_open(file_system, path.as_path(), CALIBRATION_BINARY_SIZE)?;
    if !has_contents(&*file, info.as_bytes())? {
        file.write(0, info.as_bytes(), WriteOption::FLUSH)?;
    }
    Ok(file)
}

/// Returns noise that is different with every start.
#[doc(alias = "FillWithGarbage")]
fn noise(console: &dyn Console, size: usize) -> Box<[u8]> {
    let entropy = expect_success(console.entropy());
    let seed = sha256(bytemuck::bytes_of(&entropy));
    let [key, iv]: [[u8; 0x10]; 2] = bytemuck::cast(seed);
    let mut bytes = vec![0xCC; size];
    Ctr::new(Aes128::new(&key), &iv).apply(&mut bytes);
    bytes.into()
}

struct Prodinfo {
    /// What goes to the SD card. This is the encrypted copy of the console if it has one.
    original: Option<CalibrationInfo>,
    has_secure_backup: bool,
    allows_writes: bool,
    blank: Option<CalibrationInfo>,
    noise: Box<[u8]>,
    /// Keeps other programs from changing the file.
    backup_file: Option<Box<dyn File>>,
}

impl Prodinfo {
    fn read(console: &dyn Console) -> Self {
        let mut info = CalibrationInfo::new();
        let storage = expect_success(console.open_calibration_binary());
        expect_success(storage.read(0, info.as_bytes_mut()));
        let blank = console.should_blank_prodinfo().then(|| {
            let mut blank = info.clone();
            blank.blank();
            blank
        });

        let mut allows_writes = console.should_allow_writes_to_prodinfo();
        let secure_backup = read_secure_backup(console);
        let mut has_secure_backup = secure_backup.is_some();
        if allows_writes && !has_secure_backup {
            has_secure_backup = info.is_valid_for(console.device_id());
            if has_secure_backup {
                write_secure_backup(console, &info);
            }
            allows_writes = has_secure_backup;
        }
        Self {
            original: secure_backup.or(Some(info)),
            has_secure_backup,
            allows_writes,
            blank,
            noise: Box::default(),
            backup_file: None,
        }
    }

    fn save_backup_and_wipe(
        &mut self,
        console: &dyn Console,
        file_system: &dyn FileSystem,
    ) -> String {
        self.noise = noise(console, SECURE_BACKUP_SIZE as usize);
        let info = self.original.take().expect("saved twice");
        match save_backup(file_system, &info, console.device_id()) {
            Ok(file) => self.backup_file = Some(file),
            Err(error) => {
                log!("no backup of the calibration data on the SD card: {error}");
                self.allows_writes = false;
            }
        }
        match self.has_secure_backup || info.is_valid() && !info.is_blank() {
            true => serial_number(&info),
            false => short_hash(&info),
        }
    }
}

static PRODINFO: Mutex<Option<Prodinfo>> = Mutex::new(None);

fn with_prodinfo<R>(action: impl FnOnce(&mut Prodinfo) -> R) -> R {
    let mut prodinfo = PRODINFO.lock();
    action(
        prodinfo
            .as_mut()
            .expect("the calibration data were not read"),
    )
}

/// Reads the calibration data and decides what programs may do with them.
#[doc(alias = "InitializeProdInfoManagement")]
pub(crate) fn initialize(console: &dyn Console) {
    let prodinfo = Prodinfo::read(console);
    *PRODINFO.lock() = Some(prodinfo);
}

/// Copies the calibration data to the SD card and removes them from memory. Returns what identifies
/// the console in the names of other backups.
#[doc(alias = "SaveProdInfoBackupsAndWipeMemory")]
pub(crate) fn save_backup_and_wipe(console: &dyn Console, file_system: &dyn FileSystem) -> String {
    with_prodinfo(|prodinfo| prodinfo.save_backup_and_wipe(console, file_system))
}

/// Returns whether programs get the data of [`read_blank_calibration_binary`].
#[doc(alias = "ShouldReadBlankCalibrationBinary")]
pub fn should_read_blank_calibration_binary() -> bool {
    with_prodinfo(|prodinfo| prodinfo.blank.is_some())
}

/// Returns whether programs may write to the calibration data of the console.
#[doc(alias = "IsWriteToCalibrationBinaryAllowed")]
pub fn is_write_to_calibration_binary_allowed() -> bool {
    with_prodinfo(|prodinfo| prodinfo.allows_writes)
}

/// Returns a part of the memory.
fn range(bytes: &mut [u8], offset: i64, size: usize) -> Result<&mut [u8]> {
    check_access_range(offset, size as i64, bytes.len() as i64)?;
    Ok(&mut bytes[offset as usize..][..size])
}

fn with_blank(offset: i64, size: usize, action: impl FnOnce(&mut [u8])) -> Result {
    with_prodinfo(|prodinfo| {
        let blank = prodinfo.blank.as_mut().expect("the data are not blank");
        range(blank.as_bytes_mut(), offset, size).map(action)
    })
}

/// Reads the calibration data without the secrets.
///
/// # Panics
///
/// Panics unless [`should_read_blank_calibration_binary`].
#[doc(alias = "ReadFromBlankCalibrationBinary")]
pub fn read_blank_calibration_binary(offset: i64, buffer: &mut [u8]) -> Result {
    with_blank(offset, buffer.len(), |bytes| buffer.copy_from_slice(bytes))
}

/// Changes what [`read_blank_calibration_binary`] returns until the next start of the console.
///
/// # Panics
///
/// Panics unless [`should_read_blank_calibration_binary`].
#[doc(alias = "WriteToBlankCalibrationBinary")]
pub fn write_blank_calibration_binary(offset: i64, buffer: &[u8]) -> Result {
    with_blank(offset, buffer.len(), |bytes| bytes.copy_from_slice(buffer))
}

/// Reads the noise that programs see in the place of the encrypted copy.
///
/// There is no noise before [`is_initialized`](crate::is_initialized), which is an error.
#[doc(alias = "ReadFromFakeSecureBackupStorage")]
pub fn read_fake_secure_backup(offset: i64, buffer: &mut [u8]) -> Result {
    with_prodinfo(|prodinfo| {
        let bytes = range(&mut prodinfo.noise, offset, buffer.len())?;
        buffer.copy_from_slice(bytes);
        Ok(())
    })
}

/// Changes what [`read_fake_secure_backup`] returns until the next start of the console.
#[doc(alias = "WriteToFakeSecureBackupStorage")]
pub fn write_fake_secure_backup(offset: i64, buffer: &[u8]) -> Result {
    with_prodinfo(|prodinfo| {
        range(&mut prodinfo.noise, offset, buffer.len())?.copy_from_slice(buffer);
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use ams_fs::Storage;
    use ams_results::fs;

    use super::*;
    use crate::calibration::tests::{DEVICE_ID, make};
    use crate::mock::MockConsole;

    const NAME: &str = "/atmosphere/automatic_backups/XAJ12345678901_PRODINFO.bin";

    fn console_with(info: &CalibrationInfo) -> MockConsole {
        let mut console = MockConsole::new();
        console.device_id = DEVICE_ID;
        console.calibration.write(0, info.as_bytes()).unwrap();
        console
            .sd_card
            .add("/atmosphere/automatic_backups/other", b"");
        console
    }

    fn secure_backup(console: &MockConsole) -> Vec<u8> {
        let mut bytes = vec![0; SECURE_BACKUP_SIZE as usize];
        console
            .calibration
            .read(SECURE_BACKUP_OFFSET, &mut bytes)
            .unwrap();
        bytes
    }

    #[test]
    fn a_backup_goes_to_the_sd_card() {
        let info = make();
        let console = console_with(&info);
        // An old file with other data.
        console.sd_card.add(NAME, b"old");
        let mut prodinfo = Prodinfo::read(&console);
        assert!(prodinfo.blank.is_none() && !prodinfo.allows_writes);
        let name = prodinfo.save_backup_and_wipe(&console, &console.sd_card);
        assert_eq!(name, "XAJ12345678901");
        assert_eq!(console.sd_card.get(NAME).unwrap(), info.as_bytes());
        assert!(prodinfo.original.is_none() && prodinfo.backup_file.is_some());
        // Nobody asked for writes, so the console did not change.
        assert_eq!(secure_backup(&console), [0; SECURE_BACKUP_SIZE as usize]);
        assert_eq!(prodinfo.noise.len(), SECURE_BACKUP_SIZE as usize);
        assert!(prodinfo.noise.iter().filter(|&&byte| byte == 0xCC).count() < 0x200);
    }

    #[test]
    fn writes_need_an_encrypted_copy_on_the_console() {
        let info = make();
        let mut console = console_with(&info);
        console.allows_writes_to_prodinfo = true;
        assert!(Prodinfo::read(&console).allows_writes);
        let copy = secure_backup(&console);
        assert_ne!(copy[..CalibrationInfo::SIZE], *info.as_bytes());

        // The copy counts when the data are damaged later, and it does not change.
        console.calibration.write(0x250, b"damage").unwrap();
        let mut prodinfo = Prodinfo::read(&console);
        assert!(prodinfo.allows_writes && prodinfo.has_secure_backup);
        let name = prodinfo.save_backup_and_wipe(&console, &console.sd_card);
        assert_eq!(name, "XAJ12345678901");
        assert_eq!(console.sd_card.get(NAME).unwrap(), info.as_bytes());
        assert_eq!(secure_backup(&console), copy);

        // A copy of another console does not count, and damaged data do not replace it.
        console.device_id += 1;
        let prodinfo = Prodinfo::read(&console);
        assert!(!prodinfo.allows_writes && !prodinfo.has_secure_backup);
        assert_eq!(secure_backup(&console), copy);
    }

    #[test]
    fn unknown_data_are_saved_with_their_hash() {
        let mut info = make();
        info.as_bytes_mut()[0x7000] ^= 1;
        let mut console = console_with(&info);
        console.allows_writes_to_prodinfo = true;
        console.blanks_prodinfo = true;
        let mut prodinfo = Prodinfo::read(&console);
        assert!(!prodinfo.allows_writes);
        assert_eq!(
            prodinfo.blank.as_ref().unwrap().serial_number(),
            b"XAW00000000000"
        );
        let name = prodinfo.save_backup_and_wipe(&console, &console.sd_card);
        assert_eq!(name, "02B05A16");
        let path = "/atmosphere/automatic_backups/INVALID_PRODINFO_02B05A16.bin";
        assert_eq!(console.sd_card.get(path).unwrap(), info.as_bytes());
    }

    #[test]
    fn without_a_backup_on_the_sd_card_nobody_may_write() {
        let mut console = console_with(&make());
        console.allows_writes_to_prodinfo = true;
        let mut prodinfo = Prodinfo::read(&console);
        assert!(prodinfo.allows_writes);
        console.sd_card.set_failure(Some(fs::TARGET_LOCKED));
        let name = prodinfo.save_backup_and_wipe(&console, &console.sd_card);
        assert_eq!(name, "XAJ12345678901");
        assert!(!prodinfo.allows_writes && prodinfo.original.is_none());
    }

    #[test]
    fn names_of_backups_tell_whose_data_they_are() {
        let mut info = make();
        assert_eq!(backup_name(&info, DEVICE_ID), "XAJ12345678901_PRODINFO.bin");
        // The upper byte does not count.
        assert_eq!(
            backup_name(&info, DEVICE_ID ^ 1 << 56),
            "XAJ12345678901_PRODINFO.bin"
        );
        assert_eq!(
            backup_name(&info, DEVICE_ID + 1),
            "XAJ12345678901_PRODINFO_80056EEA.bin"
        );
        info.blank();
        assert_eq!(
            backup_name(&info, DEVICE_ID),
            "INVALID_PRODINFO_835704D3.bin"
        );
    }
}
