// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Paths and the rules for their text.
//!
//! A normalized path starts with a slash and has neither empty components nor `.` or `..`.
//! [`PathFlags`] allow other starts, for example the name of a mounted file system. [`Path`] and
//! [`PathBuf`] only hold normalized paths, so file systems need no checks of their own.

use alloc::vec::Vec;
use core::fmt::{self, Write};

use ams_results::{Result, fs};

mod formatter;
mod normalizer;
#[cfg(test)]
mod tests;
mod text;

pub use formatter::{
    MOUNT_NAME_LENGTH_MAX, PathFlags, is_normalized, mount_name_length, normalize,
};
pub use text::{
    is_absolute, is_current_directory, is_dos_device_path, is_parent_directory, is_relative,
    is_sub_path, is_unc_path, is_windows_drive, is_windows_path, windows_skip_length,
};

use text::until_nul;

/// The longest name of a file or of a directory, and also the longest path in a message.
#[doc(alias = "EntryNameLengthMax")]
pub const ENTRY_NAME_LENGTH_MAX: usize = 0x300;

/// The name of the file system that gives access to a computer.
#[doc(alias = "HostRootFileSystemMountName")]
pub const HOST_ROOT_FILE_SYSTEM_MOUNT_NAME: &str = "@Host";

/// A normalized path that belongs to someone else.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Path<'a>(&'a [u8]);

/// A normalized path in memory of its own.
#[doc(alias = "Path")]
#[derive(Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PathBuf(Vec<u8>);

impl<'a> Path<'a> {
    pub const EMPTY: Self = Self(b"");
    pub const ROOT: Self = Self(b"/");

    /// Makes a path that is known when the program is built.
    ///
    /// # Panics
    ///
    /// Panics if the path is not normalized. In a constant this stops the build.
    #[doc(alias = "MakeConstantPath")]
    pub const fn from_static(path: &'static str) -> Self {
        match normalizer::is_normalized(path.as_bytes(), false) {
            Ok(Some(length)) if length == path.len() => Self(path.as_bytes()),
            _ => panic!("the path is not normalized"),
        }
    }

    /// Uses a path that starts with a slash and that must be normalized already.
    #[doc(alias = "SetUpFixedPath")]
    pub fn fixed(path: &'a [u8]) -> Result<Self> {
        let path = until_nul(path);
        match normalizer::is_normalized(path, false)? {
            Some(_) => Ok(Self(path)),
            None => Err(fs::INVALID_PATH_FORMAT),
        }
    }

    /// Uses a path if it is normalized already.
    #[doc(alias = "SetShallowBuffer")]
    pub fn normalized(path: &'a [u8], flags: PathFlags) -> Result<Option<Self>> {
        let length = is_normalized(path, flags)?;
        Ok(length.map(|length| Self(&path[..length])))
    }

    #[doc(alias = "GetString")]
    pub const fn as_bytes(self) -> &'a [u8] {
        self.0
    }

    #[doc(alias = "GetLength")]
    pub const fn len(self) -> usize {
        self.0.len()
    }

    pub const fn is_empty(self) -> bool {
        self.0.is_empty()
    }

    #[doc(alias = "IsMatchHead")]
    pub fn starts_with(self, text: &[u8]) -> bool {
        self.0.starts_with(text)
    }

    /// Returns whether this is the root of a drive, like `C:/`.
    #[doc(alias = "IsWindowsDriveRootPath")]
    pub const fn is_windows_drive_root(self) -> bool {
        is_windows_drive(self.0) && self.0.len() == 3 && text::is_separator(self.0[2])
    }

    /// Copies the path.
    pub fn to_buf(self) -> Result<PathBuf> {
        let mut buffer = PathBuf::with_capacity(self.len())?;
        buffer.0.extend_from_slice(self.0);
        Ok(buffer)
    }

    /// Returns the path of `child`, which starts at this path.
    #[doc(alias = "Combine")]
    pub fn join(self, child: Path<'_>) -> Result<PathBuf> {
        if self.is_empty() {
            return child.to_buf();
        }
        let mut path = PathBuf::with_capacity(self.len() + child.len() + 1)?;
        path.0.extend_from_slice(self.0);
        path.append_child(child.0)?;
        Ok(path)
    }

    /// Returns the paths of all directories above this path, from the root on, and then the path.
    ///
    /// ```
    /// use ams_fs::Path;
    ///
    /// let mut prefixes = Path::from_static("/a/b").prefixes();
    /// assert_eq!(prefixes.next(), Some(Path::ROOT));
    /// assert_eq!(prefixes.next(), Some(Path::from_static("/a")));
    /// assert_eq!(prefixes.next(), Some(Path::from_static("/a/b")));
    /// assert_eq!(prefixes.next(), None);
    /// ```
    #[doc(alias = "DirectoryPathParser")]
    pub fn prefixes(self) -> impl Iterator<Item = Path<'a>> {
        let path = self.0;
        let root = formatter::root_length(path);
        let mut end = 0;
        core::iter::from_fn(move || {
            if end == path.len() {
                return None;
            }
            end = if end < root {
                root
            } else {
                let start = end + usize::from(path[end] == b'/');
                path[start..]
                    .iter()
                    .position(|&byte| byte == b'/')
                    .map_or(path.len(), |length| start + length)
            };
            Some(Self(&path[..end]))
        })
    }
}

impl PathBuf {
    pub const EMPTY: Self = Self(Vec::new());

    fn with_capacity(length: usize) -> Result<Self> {
        let mut buffer = Vec::new();
        buffer
            .try_reserve_exact(length)
            .map_err(|_| fs::ALLOCATION_MEMORY_FAILED_MAKE_UNIQUE)?;
        Ok(Self(buffer))
    }

    fn normalize_with(
        path: &[u8],
        flags: PathFlags,
        replace: impl FnOnce(&mut [u8]),
    ) -> Result<Self> {
        let mut source = Path(until_nul(path)).to_buf()?.0;
        replace(&mut source);
        Self::new(&source, flags)
    }

    /// Normalizes a path.
    #[doc(alias("Initialize", "Normalize"))]
    pub fn new(path: &[u8], flags: PathFlags) -> Result<Self> {
        let path = until_nul(path);
        if is_normalized(path, flags)?.is_some() {
            return Path(path).to_buf();
        }

        // The normalized form can have a `.` and up to two slashes more, and a zero byte.
        let mut buffer = Self::with_capacity(path.len() + 4)?;
        buffer.0.resize(path.len() + 4, 0);
        let length = normalize(&mut buffer.0, path, flags)?;
        buffer.0.truncate(length);

        // Upstream turns `.\a` into `../a` when relative paths and backslashes are allowed.
        match is_normalized(&buffer.0, flags)? {
            Some(_) => Ok(buffer),
            None => Err(fs::NOT_NORMALIZED),
        }
    }

    /// Normalizes a path that can start with a drive or a computer or without a slash.
    #[doc(alias = "InitializeWithNormalization")]
    pub fn any(path: &[u8]) -> Result<Self> {
        let flags = if is_relative(path) {
            PathFlags::RELATIVE_PATH
        } else if is_windows_path(path, true) {
            PathFlags::WINDOWS_PATH
        } else {
            PathFlags::empty()
        };
        Self::new(path, flags)
    }

    /// Normalizes a path after replacing all backslashes with slashes.
    #[doc(alias = "InitializeWithReplaceBackslash")]
    pub fn with_replaced_backslashes(path: &[u8], flags: PathFlags) -> Result<Self> {
        Self::normalize_with(path, flags, |path| {
            for byte in path.iter_mut().filter(|byte| **byte == b'\\') {
                *byte = b'/';
            }
        })
    }

    /// Normalizes a path after replacing two slashes at its start with backslashes.
    #[doc(alias = "InitializeWithReplaceForwardSlashes")]
    pub fn with_replaced_slashes(path: &[u8], flags: PathFlags) -> Result<Self> {
        Self::normalize_with(path, flags, replace_leading_slashes)
    }

    /// Normalizes a path after replacing the slashes before the name of a computer with
    /// backslashes.
    #[doc(alias = "InitializeWithReplaceUnc")]
    pub fn with_replaced_unc(path: &[u8], flags: PathFlags) -> Result<Self> {
        Self::normalize_with(path, flags, |path| {
            if let Some(index) = path.windows(4).position(|window| window == b":///") {
                path[index..index + 2].fill(b'\\');
            }

            const HOST_ROOT: &[u8] = b"@Host://";
            if path.starts_with(HOST_ROOT) {
                path[HOST_ROOT.len() - 2..HOST_ROOT.len()].fill(b'\\');
            }

            replace_leading_slashes(path);
        })
    }

    /// Formats a path and normalizes it.
    #[doc(alias = "InitializeWithFormat")]
    pub fn format(arguments: fmt::Arguments<'_>, flags: PathFlags) -> Result<Self> {
        Self::new(&format(arguments)?, flags)
    }

    /// Formats a path that starts with a slash and that must be normalized already.
    #[doc(alias = "SetUpFixedPathSingleEntry")]
    #[doc(alias = "SetUpFixedPathDoubleEntry")]
    pub fn fixed(arguments: fmt::Arguments<'_>) -> Result<Self> {
        let text = format(arguments)?;
        Path::fixed(&text).and_then(Path::to_buf)
    }

    /// Returns the path of the save data with the given ID.
    #[doc(alias = "SetUpFixedPathSaveId")]
    pub fn of_save_data(id: u64) -> Result<Self> {
        Self::fixed(format_args!("/{id:016x}"))
    }

    /// Returns the path of the additional data of a type in the directory of a save data.
    #[doc(alias = "SetUpFixedPathSaveMetaName")]
    pub fn of_save_data_meta(meta_type: u32) -> Result<Self> {
        Self::fixed(format_args!("/{meta_type:08x}.meta"))
    }

    /// Returns the path of the directory with the additional data of a save data.
    #[doc(alias = "SetUpFixedPathSaveMetaDir")]
    pub fn of_save_data_meta_directory(id: u64) -> Result<Self> {
        Self::fixed(format_args!("/saveMeta/{id:016x}"))
    }

    pub fn as_path(&self) -> Path<'_> {
        Path(&self.0)
    }

    /// Adds one or more components, which must be normalized.
    #[doc(alias = "AppendChild")]
    pub fn append_child(&mut self, child: &[u8]) -> Result {
        let child = until_nul(child);
        let names = child.strip_prefix(b"/").unwrap_or(child);
        if child.is_empty() || (names.is_empty() && !self.0.is_empty()) {
            return Ok(());
        }

        self.0
            .try_reserve(names.len() + 1)
            .map_err(|_| fs::ALLOCATION_MEMORY_FAILED_MAKE_UNIQUE)?;
        let separator = self.0.pop_if(|byte| text::is_separator(*byte));
        let start = self.0.len();
        self.0.push(b'/');
        self.0.extend_from_slice(names);

        if !matches!(
            normalizer::is_normalized(&self.0[start..], true),
            Ok(Some(_))
        ) {
            self.0.truncate(start);
            self.0.extend(separator);
            return Err(fs::NOT_NORMALIZED);
        }
        Ok(())
    }

    /// Removes the last component.
    #[doc(alias = "RemoveChild")]
    pub fn remove_child(&mut self) -> Result {
        if matches!(self.0.as_slice(), b"/" | b".") {
            return Err(fs::NOT_IMPLEMENTED);
        }

        let names = match self.0.as_slice() {
            [names @ .., b'/' | b'\\'] => names,
            names => names,
        };
        let separator = names
            .iter()
            .rposition(|&byte| text::is_separator(byte))
            .ok_or(fs::NOT_IMPLEMENTED)?;
        self.0.truncate(separator.max(1));
        Ok(())
    }
}

fn replace_leading_slashes(path: &mut [u8]) {
    if path.starts_with(b"//") {
        path[..2].fill(b'\\');
    }
}

fn format(arguments: fmt::Arguments<'_>) -> Result<Vec<u8>> {
    struct Writer(Vec<u8>);

    impl Write for Writer {
        fn write_str(&mut self, text: &str) -> fmt::Result {
            self.0.try_reserve(text.len()).map_err(|_| fmt::Error)?;
            self.0.extend_from_slice(text.as_bytes());
            Ok(())
        }
    }

    let mut writer = Writer(Vec::new());
    writer
        .write_fmt(arguments)
        .map_err(|_| fs::ALLOCATION_MEMORY_FAILED_MAKE_UNIQUE)?;
    Ok(writer.0)
}

/// Prints the path and replaces bytes that are not UTF-8.
impl fmt::Display for Path<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for chunk in self.0.utf8_chunks() {
            f.write_str(chunk.valid())?;
            if !chunk.invalid().is_empty() {
                f.write_char(char::REPLACEMENT_CHARACTER)?;
            }
        }
        Ok(())
    }
}

impl fmt::Debug for Path<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "\"{self}\"")
    }
}

impl fmt::Display for PathBuf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.as_path().fmt(f)
    }
}

impl fmt::Debug for PathBuf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self.as_path())
    }
}
