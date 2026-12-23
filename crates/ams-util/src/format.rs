// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

/// Writes text into a byte buffer and drops what does not fit.
///
/// The text in the buffer always ends with a zero byte, so C code can read it.
/// Truncation can split a character.
#[derive(Debug)]
pub struct BufferWriter<'a> {
    buffer: &'a mut [u8],
    len: usize,
}

impl<'a> BufferWriter<'a> {
    pub fn new(buffer: &'a mut [u8]) -> Self {
        if let Some(first) = buffer.first_mut() {
            *first = 0;
        }
        Self { buffer, len: 0 }
    }

    /// Returns the length of everything written so far, including what was
    /// dropped.
    pub fn full_len(&self) -> usize {
        self.len
    }

    /// Returns whether text was dropped.
    pub fn is_truncated(&self) -> bool {
        self.len > self.as_bytes().len()
    }

    /// Returns the text in the buffer without the zero byte.
    pub fn as_bytes(&self) -> &[u8] {
        &self.buffer[..self.len.min(self.buffer.len().saturating_sub(1))]
    }
}

impl fmt::Write for BufferWriter<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let start = self.as_bytes().len();
        let room = self.buffer.len().saturating_sub(1) - start;
        let count = s.len().min(room);
        if let Some(buffer) = self.buffer.get_mut(start..=start + count) {
            buffer[..count].copy_from_slice(&s.as_bytes()[..count]);
            buffer[count] = 0;
        }
        self.len += s.len();
        Ok(())
    }
}

/// Formats into `buffer` as a zero terminated string.
///
/// Returns the length that the whole text has, which is not below the length
/// of the buffer if the text was truncated.
///
/// ```
/// let mut buffer = [0; 8];
/// let len = ams_util::format_to(&mut buffer, format_args!("{:08x}", 0xCAFE));
/// assert_eq!(len, 8);
/// assert_eq!(&buffer, b"0000caf\0");
/// ```
#[doc(alias = "SNPrintf")]
#[doc(alias = "TSNPrintf")]
#[doc(alias = "VSNPrintf")]
#[doc(alias = "TVSNPrintf")]
pub fn format_to(buffer: &mut [u8], arguments: fmt::Arguments<'_>) -> usize {
    let mut writer = BufferWriter::new(buffer);
    // The writer never fails, only a broken `Display` can.
    let _ = fmt::write(&mut writer, arguments);
    writer.full_len()
}
