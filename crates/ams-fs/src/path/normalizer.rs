// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_results::{Error, Result, fs};

use super::text::{at, is_invalid_character, is_separator};

/// A buffer that always keeps room for a zero byte at the end.
#[derive(Debug)]
pub(super) struct Output<'a> {
    buffer: &'a mut [u8],
    length: usize,
}

impl<'a> Output<'a> {
    pub(super) fn new(buffer: &'a mut [u8]) -> Self {
        Self { buffer, length: 0 }
    }

    pub(super) fn capacity(&self) -> usize {
        self.buffer.len()
    }

    pub(super) fn length(&self) -> usize {
        self.length
    }

    pub(super) fn push(&mut self, byte: u8) -> Result {
        if self.length + 1 >= self.buffer.len() {
            return Err(fs::TOO_LONG_PATH);
        }
        self.buffer[self.length] = byte;
        self.length += 1;
        Ok(())
    }

    /// Writes all bytes or none.
    pub(super) fn push_all(&mut self, bytes: impl ExactSizeIterator<Item = u8>) -> Result {
        if self.length + bytes.len() >= self.buffer.len() {
            return Err(fs::TOO_LONG_PATH);
        }
        bytes.into_iter().try_for_each(|byte| self.push(byte))
    }

    /// Writes the zero byte after the text.
    pub(super) fn terminate(&mut self) {
        if let Some(end) = self.buffer.get_mut(self.length) {
            *end = 0;
        }
    }
}

/// Which backslashes count as slashes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Backslashes {
    Keep,
    /// Only those directly before or after a `..`.
    NextToParent,
    All,
}

impl Backslashes {
    fn byte(self, path: &[u8], index: usize) -> u8 {
        let byte = at(path, index);
        let is_slash = byte == b'\\'
            && match self {
                Self::Keep => false,
                Self::NextToParent => {
                    index == 0 || is_before_parent(path, index) || is_after_parent(path, index)
                }
                Self::All => true,
            };
        if is_slash { b'/' } else { byte }
    }
}

fn is_before_parent(path: &[u8], index: usize) -> bool {
    at(path, index + 1) == b'.'
        && at(path, index + 2) == b'.'
        && matches!(at(path, index + 3), 0 | b'/' | b'\\')
}

fn is_after_parent(path: &[u8], index: usize) -> bool {
    index >= 3 && is_separator(path[index - 3]) && is_before_parent(path, index - 3)
}

/// Returns whether a path has a `..` next to a backslash.
#[doc(alias = "IsParentDirectoryPathReplacementNeeded")]
pub(super) fn has_parent_next_to_backslash(path: &[u8]) -> bool {
    if !is_separator(at(path, 0)) {
        return false;
    }

    path.windows(4).any(|window| {
        let [before, b'.', b'.', after] = *window else {
            return false;
        };
        is_separator(before) && is_separator(after) && (before == b'\\' || after == b'\\')
    }) || path.ends_with(b"\\..")
}

/// Checks a path that starts with a slash and returns its length when it is normalized.
#[doc(alias = "PathNormalizer")]
pub(super) const fn is_normalized(path: &[u8], all_characters: bool) -> Result<Option<usize>> {
    #[derive(Clone, Copy)]
    enum State {
        Start,
        Normal,
        FirstSeparator,
        Separator,
        CurrentDirectory,
        ParentDirectory,
    }

    let mut state = State::Start;
    let mut length = 0;
    while at(path, length) != 0 {
        let byte = path[length];
        length += 1;

        if !all_characters && !matches!(state, State::Start) && is_invalid_character(byte) {
            return Err(fs::INVALID_CHARACTER);
        }

        state = match (state, byte) {
            (State::Start, b'/') => State::FirstSeparator,
            (State::Start, _) => return Err(fs::INVALID_PATH_FORMAT),
            (State::Normal, b'/') => State::Separator,
            (_, b'/') => return Ok(None),
            (State::FirstSeparator | State::Separator, b'.') => State::CurrentDirectory,
            (State::CurrentDirectory, b'.') => State::ParentDirectory,
            _ => State::Normal,
        };
    }

    match state {
        State::Start => Err(fs::INVALID_PATH_FORMAT),
        State::Normal | State::FirstSeparator => Ok(Some(length)),
        State::Separator | State::CurrentDirectory | State::ParentDirectory => Ok(None),
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Options {
    /// The path follows a Windows prefix, where `..` in the root stays in the root.
    pub is_windows_path: bool,
    /// The path may lack the slash at the start.
    pub is_drive_relative: bool,
    pub all_characters: bool,
    pub replace_backslashes: bool,
}

/// Appends the normalized form of `path`, which starts with a slash.
///
/// When the path is too long, the output has as much of it as fits.
#[doc(alias = "PathNormalizer")]
pub(super) fn normalize(out: &mut Output<'_>, path: &[u8], options: Options) -> Result {
    let start = out.length;

    let backslashes = if options.replace_backslashes {
        Backslashes::All
    } else if has_parent_next_to_backslash(path) {
        Backslashes::NextToParent
    } else {
        Backslashes::Keep
    };

    let first = at(path, 0);
    if first != b'/' && !(first == b'\\' && options.replace_backslashes) {
        if !options.is_drive_relative {
            return Err(fs::INVALID_PATH_FORMAT);
        }
        out.push(b'/')?;
    }

    let byte = |index| backslashes.byte(path, index);
    let mut skip_next_separator = false;
    let mut index = 0;
    while byte(index) != 0 {
        if byte(index) == b'/' {
            while byte(index) == b'/' {
                index += 1;
            }
            if byte(index) == 0 {
                break;
            }

            if !skip_next_separator {
                out.push(b'/')?;
            }
            skip_next_separator = false;
        }

        let mut end = index;
        while !matches!(byte(end), 0 | b'/') {
            if !options.all_characters && is_invalid_character(byte(end)) {
                return Err(fs::INVALID_CHARACTER);
            }
            end += 1;
        }

        match &path[index..end] {
            b"." => skip_next_separator = true,
            b".." => {
                let written = &out.buffer[start..out.length];
                if let [_] = written {
                    if !options.is_windows_path {
                        return Err(fs::DIRECTORY_UNOBTAINABLE);
                    }
                    out.length = start;
                } else {
                    let parent = &written[..written.len() - 1];
                    let length = parent.iter().rposition(|&byte| byte == b'/');
                    out.length = start + length.unwrap_or(0);
                }
            }
            component => component.iter().try_for_each(|&byte| out.push(byte))?,
        }

        index = end;
    }

    if skip_next_separator {
        out.length -= 1;
    }
    if out.length == start {
        out.push(b'/')?;
    }

    is_normalized(&out.buffer[start..out.length], options.all_characters)?
        .map(drop)
        .ok_or::<Error>(fs::NOT_NORMALIZED)
}
