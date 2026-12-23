// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Takes paths apart. Unlike other file systems, a RomFS resolves `.` and `..` by itself.

use ams_results::{Result, fs};

/// The longest name of a file or a directory.
#[doc(alias = "MaxPathLength")]
pub const MAX_PATH_LENGTH: usize = 0x300;

/// A name inside of a path.
///
/// It knows the whole path because the parent of an entry is found by going back in it.
#[derive(Clone, Copy, Debug)]
pub(super) struct EntryName<'a> {
    path: &'a [u8],
    start: usize,
    end: usize,
}

impl<'a> EntryName<'a> {
    pub(super) const ROOT: Self = Self {
        path: b"",
        start: 0,
        end: 0,
    };

    pub(super) fn as_bytes(&self) -> &'a [u8] {
        &self.path[self.start..self.end]
    }

    pub(super) fn is_current_directory(&self) -> bool {
        self.as_bytes() == b"."
    }

    pub(super) fn is_parent_directory(&self) -> bool {
        self.as_bytes() == b".."
    }

    pub(super) fn is_root_directory(&self) -> bool {
        self.start == self.end
    }

    /// Finds the name of the directory that has this entry.
    #[doc(alias = "GetParentDirectoryName")]
    pub(super) fn parent(&self) -> Result<Self> {
        let path = self.path;
        let mut start = self.start;
        // One past the last byte of the parent.
        let mut end = self.end;

        // How many names are left to go back.
        let mut depth = if self.is_parent_directory() { 2 } else { 1 };
        if start > 0 {
            let mut length = 0;
            let mut left = start;
            while left > 0 {
                let mut head = left - 1;
                if path[head] == b'/' {
                    match &path[head + 1..head + 1 + length] {
                        b"." => depth += 1,
                        b".." => depth += 2,
                        _ => {}
                    }
                    if depth == 0 {
                        start = head + 1;
                        break;
                    }

                    while head > 0 && path[head] == b'/' {
                        head -= 1;
                    }
                    // Only separators are left when the path has nothing before them.
                    end = if path[head] == b'/' { 0 } else { head + 1 };
                    length = 0;
                    depth -= 1;
                    if end == 0 {
                        break;
                    }
                }
                length += 1;
                left = head;
            }
            if depth != 0 {
                return Err(fs::DIRECTORY_UNOBTAINABLE);
            }
        }

        if end <= 1 {
            (start, end) = (0, 0);
        }
        Ok(Self { path, start, end })
    }
}

/// Goes through the names of a path from left to right.
#[derive(Debug)]
pub(super) struct PathParser<'a> {
    path: &'a [u8],
    previous_start: usize,
    previous_end: usize,
    next: usize,
    is_finished: bool,
}

impl<'a> PathParser<'a> {
    pub(super) fn new(path: &'a [u8]) -> Result<Self> {
        let separators = path.iter().take_while(|&&byte| byte == b'/').count();
        if separators == 0 {
            return Err(fs::DBM_INVALID_PATH_FORMAT);
        }
        Ok(Self {
            path,
            previous_start: separators - 1,
            previous_end: separators - 1,
            next: separators,
            is_finished: false,
        })
    }

    pub(super) fn is_finished(&self) -> bool {
        self.is_finished
    }

    pub(super) fn is_directory_path(&self) -> bool {
        match &self.path[self.next..] {
            b"" => self.path[self.next - 1] == b'/',
            rest => matches!(rest, b"." | b".."),
        }
    }

    /// Returns the current name and moves on to the next one.
    #[doc(alias = "GetNextDirectoryName")]
    pub(super) fn next_directory_name(&mut self) -> Result<EntryName<'a>> {
        let name = self.directory_name()?;

        let rest = &self.path[self.next..];
        self.previous_start = self.next;
        match rest.iter().position(|&byte| byte == b'/') {
            Some(length) => {
                let separators = rest[length..].iter().take_while(|&&byte| byte == b'/');
                self.previous_end = self.next + length;
                self.next = self.previous_end + separators.count();
                self.is_finished |= self.next == self.path.len();
            }
            None => {
                self.previous_end = self.path.len();
                self.next = self.path.len();
                self.is_finished = true;
            }
        }
        Ok(name)
    }

    #[doc(alias = "GetAsDirectoryName")]
    pub(super) fn directory_name(&self) -> Result<EntryName<'a>> {
        self.name().ok_or(fs::DBM_DIRECTORY_NAME_TOO_LONG)
    }

    #[doc(alias = "GetAsFileName")]
    pub(super) fn file_name(&self) -> Result<EntryName<'a>> {
        self.name().ok_or(fs::DBM_FILE_NAME_TOO_LONG)
    }

    fn name(&self) -> Option<EntryName<'a>> {
        (self.previous_end - self.previous_start <= MAX_PATH_LENGTH).then_some(EntryName {
            path: self.path,
            start: self.previous_start,
            end: self.previous_end,
        })
    }
}
