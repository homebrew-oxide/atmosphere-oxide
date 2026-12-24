// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The names of mounted file systems.

use alloc::boxed::Box;
use core::fmt;

use ams_fs::path::{
    HOST_ROOT_FILE_SYSTEM_MOUNT_NAME, MOUNT_NAME_LENGTH_MAX, is_unc_path, is_windows_drive,
};
use ams_results::{Result, fs};

/// Names that start with this character are for the library.
#[doc(alias = "ReservedMountNamePrefixCharacter")]
const RESERVED_PREFIX: u8 = b'@';

#[doc(alias = "SdCardFileSystemMountName")]
pub const SD_CARD_FILE_SYSTEM_MOUNT_NAME: &str = "@Sdcard";
#[doc(alias = "GameCardFileSystemMountName")]
pub const GAME_CARD_FILE_SYSTEM_MOUNT_NAME: &str = "@Gc";

#[doc(alias = "BisCalibrationFilePartitionMountName")]
pub const BIS_CALIBRATION_FILE_PARTITION_MOUNT_NAME: &str = "@CalibFile";
#[doc(alias = "BisSafeModePartitionMountName")]
pub const BIS_SAFE_MODE_PARTITION_MOUNT_NAME: &str = "@Safe";
#[doc(alias = "BisUserPartitionMountName")]
pub const BIS_USER_PARTITION_MOUNT_NAME: &str = "@User";
#[doc(alias = "BisSystemPartitionMountName")]
pub const BIS_SYSTEM_PARTITION_MOUNT_NAME: &str = "@System";

#[doc(alias = "ContentStorageSystemMountName")]
pub const CONTENT_STORAGE_SYSTEM_MOUNT_NAME: &str = "@SystemContent";
#[doc(alias = "ContentStorageUserMountName")]
pub const CONTENT_STORAGE_USER_MOUNT_NAME: &str = "@UserContent";
#[doc(alias = "ContentStorageSdCardMountName")]
pub const CONTENT_STORAGE_SD_CARD_MOUNT_NAME: &str = "@SdCardContent";

#[doc(alias = "RegisteredUpdatePartitionMountName")]
pub const REGISTERED_UPDATE_PARTITION_MOUNT_NAME: &str = "@RegUpdate";

/// The start of a path that every program understands, like `@User:`.
///
/// Names of mounted file systems only mean something inside of one program, so paths for services
/// need this instead.
#[doc(alias = "ICommonMountNameGenerator")]
pub type CommonMountName = Box<dyn fmt::Display + Send + Sync>;

/// A common mount name that never changes.
pub(crate) struct FixedName(pub &'static str);

impl fmt::Display for FixedName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:", self.0)
    }
}

/// The name of a mounted file system.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct MountName {
    bytes: [u8; MOUNT_NAME_LENGTH_MAX],
    length: u8,
}

impl MountName {
    #[doc(alias = "SetMountName")]
    pub fn new(name: &str) -> Result<Self> {
        if name.is_empty() || name.len() > MOUNT_NAME_LENGTH_MAX {
            return Err(fs::INVALID_MOUNT_NAME);
        }
        let mut bytes = [0; MOUNT_NAME_LENGTH_MAX];
        bytes[..name.len()].copy_from_slice(name.as_bytes());
        Ok(Self {
            bytes,
            length: name.len() as u8,
        })
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..usize::from(self.length)]
    }
}

impl fmt::Debug for MountName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "\"{}\"", self.as_bytes().escape_ascii())
    }
}

#[doc(alias = "IsValidMountName")]
fn is_valid(name: &str) -> bool {
    let name = name.as_bytes();
    match name {
        [] => false,
        // Single letters are the drives of a computer.
        [letter] if letter.is_ascii_alphabetic() => false,
        _ => {
            name.len() <= MOUNT_NAME_LENGTH_MAX
                && !name.iter().any(|byte| matches!(byte, b':' | b'/' | 0))
        }
    }
}

#[doc(alias = "IsReservedMountName")]
pub(crate) fn is_reserved(name: &str) -> bool {
    name.as_bytes().first() == Some(&RESERVED_PREFIX)
}

#[doc(alias = "CheckMountNameAllowingReserved")]
pub(crate) fn check_allowing_reserved(name: &str) -> Result {
    match is_valid(name) {
        true => Ok(()),
        false => Err(fs::INVALID_MOUNT_NAME),
    }
}

/// Returns an error if a program must not use the name for a file system.
pub fn check_mount_name(name: &str) -> Result {
    check_allowing_reserved(name)?;
    match is_reserved(name) {
        true => Err(fs::INVALID_MOUNT_NAME),
        false => Ok(()),
    }
}

/// Returns the bytes before the first zero, like for a string of upstream.
pub(crate) fn until_zero(path: &[u8]) -> &[u8] {
    let end = path.iter().position(|&byte| byte == 0);
    &path[..end.unwrap_or(path.len())]
}

/// Splits a path like `name:/directory/file` after the colon. Paths of a computer belong to the
/// mounted root of the computer.
#[doc(alias = "GetMountNameAndSubPath")]
pub(crate) fn split(path: &[u8]) -> Result<(&[u8], &[u8])> {
    if is_windows_drive(path) || is_unc_path(path, true, true) {
        return Ok((HOST_ROOT_FILE_SYSTEM_MOUNT_NAME.as_bytes(), path));
    }

    let colon = path
        .iter()
        .take(MOUNT_NAME_LENGTH_MAX + 1)
        .position(|&byte| byte == b':')
        .filter(|&length| length > 0)
        .ok_or(fs::INVALID_MOUNT_NAME)?;
    let sub_path = &path[colon + 1..];
    if !matches!(sub_path, [b'/' | b'\\', ..]) {
        return Err(fs::INVALID_PATH_FORMAT);
    }
    Ok((&path[..colon], sub_path))
}
