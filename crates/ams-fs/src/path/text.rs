// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Properties of the text of a path.
//!
//! All functions here take any text. They treat it as ending at its first zero byte.

const DRIVE_LENGTH: usize = 2;
const UNC_PREFIX_LENGTH: usize = 2;
const DOS_DEVICE_PREFIX_LENGTH: usize = 4;

/// Returns the byte at `index`, or zero after the end.
pub(crate) const fn at(path: &[u8], index: usize) -> u8 {
    if index < path.len() { path[index] } else { 0 }
}

/// Returns the bytes from `index` on.
pub(crate) const fn from(path: &[u8], index: usize) -> &[u8] {
    match path.split_at_checked(index) {
        Some((_, rest)) => rest,
        None => &[],
    }
}

/// Returns the bytes before the first zero byte.
pub(crate) const fn until_nul(path: &[u8]) -> &[u8] {
    let mut length = 0;
    while at(path, length) != 0 {
        length += 1;
    }
    path.split_at(length).0
}

pub(crate) const fn is_separator(byte: u8) -> bool {
    matches!(byte, b'/' | b'\\')
}

#[doc(alias = "IsInvalidCharacter")]
pub(crate) const fn is_invalid_character(byte: u8) -> bool {
    matches!(byte, b':' | b'*' | b'?' | b'<' | b'>' | b'|')
}

#[doc(alias = "IsInvalidCharacterForHostName")]
pub(crate) const fn is_invalid_character_for_host_name(byte: u8) -> bool {
    matches!(byte, b':' | b'*' | b'<' | b'>' | b'|' | b'$')
}

#[doc(alias = "IsInvalidCharacterForMountName")]
pub(crate) const fn is_invalid_character_for_mount_name(byte: u8) -> bool {
    matches!(byte, b'*' | b'?' | b'<' | b'>' | b'|')
}

/// Returns whether a path starts like `\\.\` or `\\?\`.
#[doc(alias = "IsDosDevicePath")]
pub const fn is_dos_device_path(path: &[u8]) -> bool {
    at(path, 0) == b'\\'
        && at(path, 1) == b'\\'
        && matches!(at(path, 2), b'.' | b'?')
        && is_separator(at(path, 3))
}

/// Returns whether a path starts with two of the allowed separators, like `\\server\share`.
#[doc(alias = "IsUncPath")]
pub const fn is_unc_path(path: &[u8], allow_slash: bool, allow_backslash: bool) -> bool {
    (allow_slash && at(path, 0) == b'/' && at(path, 1) == b'/')
        || (allow_backslash && at(path, 0) == b'\\' && at(path, 1) == b'\\')
}

/// Returns whether a path starts like `C:`.
#[doc(alias = "IsWindowsDrive")]
pub const fn is_windows_drive(path: &[u8]) -> bool {
    at(path, 0).is_ascii_alphabetic() && at(path, 1) == b':'
}

/// Returns whether a path names something on a computer with Windows.
#[doc(alias = "IsWindowsPath")]
pub const fn is_windows_path(path: &[u8], allow_slash_unc: bool) -> bool {
    is_windows_drive(path) || is_dos_device_path(path) || is_unc_path(path, allow_slash_unc, true)
}

/// Returns the length of what a Windows path starts with, or zero.
#[doc(alias = "GetWindowsSkipLength")]
pub const fn windows_skip_length(path: &[u8]) -> usize {
    if is_dos_device_path(path) {
        DOS_DEVICE_PREFIX_LENGTH
    } else if is_windows_drive(path) {
        DRIVE_LENGTH
    } else if is_unc_path(path, true, true) {
        UNC_PREFIX_LENGTH
    } else {
        0
    }
}

#[doc(alias = "IsPathAbsolute")]
pub const fn is_absolute(path: &[u8]) -> bool {
    is_windows_path(path, false) || at(path, 0) == b'/'
}

#[doc(alias = "IsPathRelative")]
pub const fn is_relative(path: &[u8]) -> bool {
    at(path, 0) != 0 && !is_absolute(path)
}

/// Returns whether the first component of a path is `.`.
#[doc(alias = "IsCurrentDirectory")]
pub const fn is_current_directory(path: &[u8]) -> bool {
    at(path, 0) == b'.' && matches!(at(path, 1), 0 | b'/')
}

/// Returns whether the first component of a path is `..`.
#[doc(alias = "IsParentDirectory")]
pub const fn is_parent_directory(path: &[u8]) -> bool {
    at(path, 0) == b'.' && at(path, 1) == b'.' && matches!(at(path, 2), 0 | b'/')
}

#[doc(alias = "IsPathStartWithCurrentDirectory")]
pub(crate) const fn starts_with_dots(path: &[u8]) -> bool {
    is_current_directory(path) || is_parent_directory(path)
}

/// Returns whether one of two different paths is inside of the other one.
#[doc(alias = "IsSubPath")]
pub const fn is_sub_path(a: &[u8], b: &[u8]) -> bool {
    if is_unc_path(a, true, true) != is_unc_path(b, true, true) {
        return false;
    }

    if at(a, 0) == b'/' && at(b, 0) == b'/' && (at(a, 1) == 0) != (at(b, 1) == 0) {
        return true;
    }

    let mut index = 0;
    loop {
        let (a, b) = (at(a, index), at(b, index));
        if a == 0 {
            return b == b'/';
        } else if b == 0 {
            return a == b'/';
        } else if a != b {
            return false;
        }
        index += 1;
    }
}
