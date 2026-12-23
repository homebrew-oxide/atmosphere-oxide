// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt::{self, Write};

use ams_fs::path::{ENTRY_NAME_LENGTH_MAX, is_unc_path, is_windows_path, mount_name_length};
use ams_results::{Result, fs};
use ams_sf::values;
use bytemuck::{Pod, Zeroable};

/// A path in a message. Zeros fill the rest.
///
/// Clients can send any bytes, so a server makes an [`ams_fs::PathBuf`] out of it first.
#[doc(alias = "FspPath")]
#[derive(Clone, Copy, PartialEq, Eq, Pod, Zeroable)]
#[repr(transparent)]
pub struct Path([u8; ENTRY_NAME_LENGTH_MAX + 1]);

const _: () = assert!(size_of::<Path>() == 0x301 && align_of::<Path>() == 1);

values!(Path);

impl Path {
    /// Copies a path as it is.
    pub fn new(path: &[u8]) -> Result<Self> {
        let mut encoded = Self::zeroed();
        if path.len() > ENTRY_NAME_LENGTH_MAX {
            return Err(fs::TOO_LONG_PATH);
        }
        encoded.0[..path.len()].copy_from_slice(path);
        Ok(encoded)
    }

    /// Copies a path that is known when the program is built, and cuts it when it is too long.
    #[doc(alias = "Encode")]
    pub const fn from_static(path: &'static str) -> Self {
        let path = path.as_bytes();
        let mut encoded = [0; ENTRY_NAME_LENGTH_MAX + 1];
        let mut index = 0;
        while index < path.len() && index < ENTRY_NAME_LENGTH_MAX {
            encoded[index] = path[index];
            index += 1;
        }
        Self(encoded)
    }

    /// Copies a path and brings the separators into the form that the services expect.
    ///
    /// Paths to a computer start with backslashes, all others have none.
    #[doc(alias = "ConvertToFspPath")]
    pub fn convert(path: &[u8]) -> Result<Self> {
        let mut path = Self::new(path)?;
        path.convert_separators()?;
        Ok(path)
    }

    /// Formats a path like [`convert`](Self::convert).
    #[doc(alias = "FormatToFspPath")]
    pub fn format(arguments: fmt::Arguments<'_>) -> Result<Self> {
        struct Writer {
            path: Path,
            length: usize,
        }

        impl Write for Writer {
            fn write_str(&mut self, text: &str) -> fmt::Result {
                let end = self.length + text.len();
                // The last byte stays zero.
                self.path.0[..ENTRY_NAME_LENGTH_MAX]
                    .get_mut(self.length..end)
                    .ok_or(fmt::Error)?
                    .copy_from_slice(text.as_bytes());
                self.length = end;
                Ok(())
            }
        }

        let mut writer = Writer {
            path: Self::zeroed(),
            length: 0,
        };
        writer.write_fmt(arguments).map_err(|_| fs::TOO_LONG_PATH)?;
        writer.path.convert_separators()?;
        Ok(writer.path)
    }

    fn convert_separators(&mut self) -> Result {
        let mount_name_length = mount_name_length(self.as_bytes())?;
        let is_host_root = self.0.starts_with(b"@Host:");
        let path = &mut self.0[mount_name_length..];

        if !is_windows_path(path, true) {
            self.replace_backslashes();
        } else if (mount_name_length == 0 || is_host_root) && is_unc_path(path, true, false) {
            path[..2].fill(b'\\');
        }
        Ok(())
    }

    /// Turns all backslashes into slashes.
    pub fn replace_backslashes(&mut self) {
        for byte in self.0.iter_mut().filter(|byte| **byte == b'\\') {
            *byte = b'/';
        }
    }

    /// Returns the bytes before the first zero.
    #[doc(alias = "GetPathLength")]
    pub fn as_bytes(&self) -> &[u8] {
        let length = self.0.iter().position(|&byte| byte == 0);
        &self.0[..length.unwrap_or(ENTRY_NAME_LENGTH_MAX)]
    }
}

impl Default for Path {
    fn default() -> Self {
        Self::zeroed()
    }
}

impl fmt::Debug for Path {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "\"{}\"", self.as_bytes().escape_ascii())
    }
}
