// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_results::{Result, fs};
use bitflags::bitflags;

use super::normalizer::{self, Options, Output};
use super::text::{
    at, from, is_dos_device_path, is_invalid_character, is_invalid_character_for_host_name,
    is_invalid_character_for_mount_name, is_separator, is_unc_path, is_windows_drive,
    is_windows_path, starts_with_dots, until_nul,
};

/// The longest name of a mounted file system.
#[doc(alias = "MountNameLengthMax")]
pub const MOUNT_NAME_LENGTH_MAX: usize = 15;

bitflags! {
    /// What a path may have besides components that start at the root.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct PathFlags: u32 {
        /// Backslashes separate components, and the path may start with a drive or a computer.
        const WINDOWS_PATH = 1 << 0;
        /// The path may start with `.` or without a slash.
        const RELATIVE_PATH = 1 << 1;
        const EMPTY_PATH = 1 << 2;
        /// The path may start with the name of a mounted file system and a colon.
        const MOUNT_NAME = 1 << 3;
        /// Backslashes are characters of names.
        const BACKSLASH = 1 << 4;
        /// Names may have characters that are special on other systems, such as `*`.
        const ALL_CHARACTERS = 1 << 5;
    }
}

fn check_name(name: &[u8], is_invalid: fn(u8) -> bool) -> Result {
    if name == b".." {
        return Err(fs::INVALID_PATH_FORMAT);
    }
    if name.iter().any(|&byte| is_invalid(byte)) {
        return Err(fs::INVALID_CHARACTER);
    }
    Ok(())
}

fn check_shared_name(name: &[u8]) -> Result {
    if name == b"." {
        return Err(fs::INVALID_PATH_FORMAT);
    }
    check_name(name, is_invalid_character)
}

fn check_host_name(name: &[u8]) -> Result {
    check_name(name, is_invalid_character_for_host_name)
}

/// Returns whether there is a backslash, which must be allowed.
#[doc(alias = "CheckInvalidBackslash")]
fn has_backslash(path: &[u8], flags: PathFlags) -> Result<bool> {
    let has_backslash = path.contains(&b'\\');
    if has_backslash && !flags.intersects(PathFlags::WINDOWS_PATH | PathFlags::BACKSLASH) {
        return Err(fs::INVALID_CHARACTER);
    }
    Ok(has_backslash)
}

fn mount_name_length_within(path: &[u8], limit: usize) -> Result<usize> {
    let mut length = 0;
    while length < limit && at(path, length) != 0 {
        let byte = path[length];
        if is_separator(byte) {
            return Ok(0);
        }
        length += 1;
        if byte == b':' {
            break;
        }
    }

    // A single letter is a drive.
    if length <= 2 || path[length - 1] != b':' {
        return Ok(0);
    }

    if path[..length]
        .iter()
        .any(|&byte| is_invalid_character_for_mount_name(byte))
    {
        return Err(fs::INVALID_CHARACTER);
    }
    Ok(length)
}

/// Returns the length of the name of the mounted file system at the start of a path together with
/// its colon, or zero without one.
#[doc(alias = "SkipMountName")]
#[doc(alias = "ParseMountName")]
pub fn mount_name_length(path: &[u8]) -> Result<usize> {
    mount_name_length_within(path, MOUNT_NAME_LENGTH_MAX + 1)
}

/// Returns the length of a `.` at the start of a path.
#[doc(alias = "SkipRelativeDotPath")]
#[doc(alias = "ParseRelativeDotPath")]
fn relative_dot_length(path: &[u8]) -> Result<usize> {
    if at(path, 0) == b'.' && matches!(at(path, 1), 0 | b'/' | b'\\') {
        return Ok(1);
    }
    if at(path, 0) == b'.' && at(path, 1) == b'.' {
        return Err(fs::DIRECTORY_UNOBTAINABLE);
    }
    Ok(0)
}

/// What a Windows path starts with.
#[derive(Clone, Copy, Debug, Default)]
struct WindowsPrefix {
    /// The length without the slash that [`has_slash_before_windows_path`] finds.
    length: usize,
    /// The normalized form has backslashes instead of slashes.
    uses_backslashes: bool,
    is_normalized: bool,
}

/// Returns whether a slash between the mount name and a Windows path has no meaning.
fn has_slash_before_windows_path(path: &[u8], has_mount_name: bool) -> bool {
    has_mount_name
        && at(path, 0) == b'/'
        && (is_unc_path(from(path, 1), false, true) || is_windows_drive(from(path, 1)))
}

#[doc(alias = "SkipWindowsPath")]
#[doc(alias = "ParseWindowsPath")]
fn windows_prefix(path: &[u8]) -> Result<WindowsPrefix> {
    if is_windows_drive(path) {
        let mut length = 2;
        while at(path, length) != 0 {
            if is_invalid_character(path[length]) {
                return Err(fs::INVALID_CHARACTER);
            }
            if is_separator(path[length]) {
                break;
            }
            length += 1;
        }
        return Ok(WindowsPrefix {
            length,
            uses_backslashes: false,
            is_normalized: true,
        });
    }

    if is_dos_device_path(path) {
        // The last separator only belongs to the prefix when a drive follows.
        let length = if is_windows_drive(from(path, 4)) {
            6
        } else {
            3
        };
        return Ok(WindowsPrefix {
            length,
            uses_backslashes: true,
            is_normalized: true,
        });
    }

    if is_unc_path(path, false, true) {
        let length = unc_prefix_length(path)?;
        return Ok(WindowsPrefix {
            length,
            uses_backslashes: true,
            is_normalized: !path[..length].contains(&b'/'),
        });
    }

    Ok(WindowsPrefix {
        is_normalized: true,
        ..Default::default()
    })
}

/// Returns the length of the names of a computer and of its share. It is zero without a share.
fn unc_prefix_length(path: &[u8]) -> Result<usize> {
    let host = from(path, 2);
    if is_separator(at(host, 0)) {
        return Err(fs::INVALID_PATH_FORMAT);
    }
    let Some(host_length) = host.iter().position(|&byte| is_separator(byte)) else {
        return Ok(0);
    };

    let share = from(host, host_length + 1);
    if is_separator(at(share, 0)) {
        return Err(fs::INVALID_PATH_FORMAT);
    }
    check_host_name(&host[..host_length])?;

    let share_length = share
        .iter()
        .position(|&byte| is_separator(byte))
        .unwrap_or(share.len());
    if share_length == 0 {
        return Err(fs::INVALID_PATH_FORMAT);
    }
    check_shared_name(&share[..share_length])?;

    Ok(2 + host_length + 1 + share_length)
}

/// Checks a path and returns its length when it is normalized.
#[doc(alias = "PathFormatter")]
#[doc(alias = "CheckPathFormat")]
pub fn is_normalized(path: &[u8], flags: PathFlags) -> Result<Option<usize>> {
    let path = until_nul(path);
    if core::str::from_utf8(path).is_err() {
        return Err(fs::INVALID_PATH_FORMAT);
    }

    let allows = |flag| flags.contains(flag);
    let require = |flags_match: bool| -> Result {
        if flags_match {
            Ok(())
        } else {
            Err(fs::INVALID_PATH_FORMAT)
        }
    };

    if path.is_empty() {
        require(allows(PathFlags::EMPTY_PATH))?;
        return Ok(Some(0));
    }

    if path[0] != b'/' {
        require(flags.intersects(
            PathFlags::WINDOWS_PATH | PathFlags::RELATIVE_PATH | PathFlags::MOUNT_NAME,
        ))?;
    }
    if is_windows_path(path, false) {
        require(allows(PathFlags::WINDOWS_PATH))?;
    }

    let mount_name_length = mount_name_length(path)?;
    if mount_name_length > 0 {
        require(allows(PathFlags::MOUNT_NAME))?;
    }
    let path = from(path, mount_name_length);

    if at(path, 0) != b'/' && !starts_with_dots(path) && !is_windows_path(path, false) {
        require(allows(PathFlags::RELATIVE_PATH))?;
        require(!is_invalid_character(at(path, 0)))?;
        return Ok(None);
    }

    let relative_length = relative_dot_length(path)?;
    let path = from(path, relative_length);
    if relative_length > 0 {
        require(allows(PathFlags::RELATIVE_PATH))?;
        if path.is_empty() {
            return Ok(Some(mount_name_length + relative_length));
        }
    }

    if has_slash_before_windows_path(path, mount_name_length > 0) {
        require(allows(PathFlags::WINDOWS_PATH))?;
        return Ok(None);
    }
    let prefix = windows_prefix(path)?;
    if !prefix.is_normalized {
        require(allows(PathFlags::WINDOWS_PATH))?;
        return Ok(None);
    }
    let path = from(path, prefix.length);
    if prefix.length > 0 {
        require(allows(PathFlags::WINDOWS_PATH))?;
        require(relative_length == 0)?;
        if path.is_empty() || path.contains(&b'\\') {
            return Ok(None);
        }
    }

    if allows(PathFlags::BACKSLASH) && normalizer::has_parent_next_to_backslash(path) {
        return Ok(None);
    }
    if has_backslash(path, flags)? && !allows(PathFlags::BACKSLASH) {
        return Ok(None);
    }

    let length = normalizer::is_normalized(path, allows(PathFlags::ALL_CHARACTERS))?;
    Ok(length.map(|length| mount_name_length + relative_length + prefix.length + length))
}

/// Writes the normalized form of a path with a zero byte at the end and returns its length.
///
/// When this fails because the path is too long, `dst` has as much of it as fits.
#[doc(alias = "PathFormatter")]
pub fn normalize(dst: &mut [u8], path: &[u8], flags: PathFlags) -> Result<usize> {
    let mut out = Output::new(dst);
    let result = normalize_into(&mut out, until_nul(path), flags);
    if matches!(result, Ok(()) | Err(fs::TOO_LONG_PATH)) {
        out.terminate();
    }
    result.map(|()| out.length())
}

fn normalize_into(out: &mut Output<'_>, path: &[u8], flags: PathFlags) -> Result {
    if path.is_empty() {
        return if flags.contains(PathFlags::EMPTY_PATH) {
            Ok(())
        } else {
            Err(fs::INVALID_PATH_FORMAT)
        };
    }

    let mut path = path;
    let mut has_mount_name = false;
    if flags.contains(PathFlags::MOUNT_NAME) {
        let limit = out.capacity().min(MOUNT_NAME_LENGTH_MAX + 1);
        let length = mount_name_length_within(path, limit)?;
        out.push_all(path[..length].iter().copied())?;
        path = from(path, length);
        has_mount_name = length > 0;
    }

    let mut is_drive_relative = false;
    if at(path, 0) != b'/' && !starts_with_dots(path) && !is_windows_path(path, false) {
        if !flags.contains(PathFlags::RELATIVE_PATH) || is_invalid_character(at(path, 0)) {
            return Err(fs::INVALID_PATH_FORMAT);
        }
        out.push(b'.')?;
        is_drive_relative = true;
    }

    if flags.contains(PathFlags::RELATIVE_PATH) {
        let length = relative_dot_length(path)?;
        out.push_all(path[..length].iter().copied())?;
        path = from(path, length);
        if path.is_empty() {
            return Ok(());
        }
    }

    let mut is_windows_path = false;
    if flags.contains(PathFlags::WINDOWS_PATH) {
        if has_slash_before_windows_path(path, has_mount_name) {
            path = from(path, 1);
            is_windows_path = true;
        }

        let prefix = windows_prefix(path)?;
        let (written, rest) = path.split_at(prefix.length);
        out.push_all(written.iter().map(|&byte| match byte {
            b'/' if prefix.uses_backslashes => b'\\',
            byte => byte,
        }))?;
        path = rest;
        if path.is_empty() {
            return out.push(b'/');
        }
        is_windows_path |= prefix.length > 0;
    }

    let replace_backslashes =
        has_backslash(path, flags)? && flags.contains(PathFlags::WINDOWS_PATH);
    normalizer::normalize(
        out,
        path,
        Options {
            is_windows_path,
            is_drive_relative,
            all_characters: flags.contains(PathFlags::ALL_CHARACTERS),
            replace_backslashes,
        },
    )
}

/// Returns the length of the shortest prefix of a normalized path that is a directory.
pub(super) fn root_length(path: &[u8]) -> usize {
    let start = mount_name_length(path).unwrap_or(0);
    if at(path, start) == b'.' {
        return start + 1;
    }

    let prefix = windows_prefix(from(path, start)).unwrap_or_default();
    let end = start + prefix.length;
    end + usize::from(at(path, end) == b'/')
}
