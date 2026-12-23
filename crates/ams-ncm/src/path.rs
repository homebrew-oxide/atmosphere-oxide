// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt::{self, Write};

use ams_fs::path::ENTRY_NAME_LENGTH_MAX;
use ams_results::{Result, fs};
use bytemuck::{Pod, Zeroable};

/// The path of a content in a message. Zeros fill the rest.
///
/// It starts with the name of a file system, such as `@SystemContent:`, which the file system
/// service knows. Clients can send any bytes.
#[derive(Clone, Copy, PartialEq, Eq, Pod, Zeroable)]
#[repr(C, align(4))]
pub struct Path([u8; ENTRY_NAME_LENGTH_MAX]);

const _: () = assert!(size_of::<Path>() == 0x300 && align_of::<Path>() == 4);

impl Path {
    pub const EMPTY: Self = Self([0; ENTRY_NAME_LENGTH_MAX]);

    /// Copies a path that is known when the program is built, and cuts it when it is too long.
    #[doc(alias = "Encode")]
    pub const fn from_static(path: &'static str) -> Self {
        let path = path.as_bytes();
        let mut encoded = Self::EMPTY;
        let mut index = 0;
        while index < path.len() && index < ENTRY_NAME_LENGTH_MAX - 1 {
            encoded.0[index] = path[index];
            index += 1;
        }
        encoded
    }

    pub fn new(path: &[u8]) -> Result<Self> {
        let mut encoded = Self::EMPTY;
        // The last byte stays zero.
        encoded.0[..ENTRY_NAME_LENGTH_MAX - 1]
            .get_mut(..path.len())
            .ok_or(fs::TOO_LONG_PATH)?
            .copy_from_slice(path);
        Ok(encoded)
    }

    pub fn format(arguments: fmt::Arguments<'_>) -> Result<Self> {
        struct Writer {
            path: Path,
            length: usize,
        }

        impl Write for Writer {
            fn write_str(&mut self, text: &str) -> fmt::Result {
                let end = self.length + text.len();
                self.path.0[..ENTRY_NAME_LENGTH_MAX - 1]
                    .get_mut(self.length..end)
                    .ok_or(fmt::Error)?
                    .copy_from_slice(text.as_bytes());
                self.length = end;
                Ok(())
            }
        }

        let mut writer = Writer {
            path: Self::EMPTY,
            length: 0,
        };
        writer.write_fmt(arguments).map_err(|_| fs::TOO_LONG_PATH)?;
        Ok(writer.path)
    }

    /// Returns the bytes before the first zero.
    #[doc(alias = "GetLength")]
    pub fn as_bytes(&self) -> &[u8] {
        let length = self.0.iter().position(|&byte| byte == 0);
        &self.0[..length.unwrap_or(ENTRY_NAME_LENGTH_MAX - 1)]
    }

    pub const fn is_empty(&self) -> bool {
        self.0[0] == 0
    }

    /// Returns whether there is a zero after the path.
    pub fn is_valid(&self) -> bool {
        self.0.contains(&0)
    }
}

impl Default for Path {
    fn default() -> Self {
        Self::EMPTY
    }
}

impl fmt::Debug for Path {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "\"{}\"", self.as_bytes().escape_ascii())
    }
}
