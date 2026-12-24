// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use crate::Error;

/// Compressed data that is being written.
#[derive(Debug)]
pub struct Writer<'a> {
    buffer: &'a mut [u8],
    position: usize,
}

impl<'a> Writer<'a> {
    pub fn new(buffer: &'a mut [u8]) -> Self {
        Self {
            buffer,
            position: 0,
        }
    }

    pub fn position(&self) -> usize {
        self.position
    }

    pub fn push(&mut self, byte: u8) -> Result<(), Error> {
        self.extend(&[byte])
    }

    pub fn extend(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let end = self.position + bytes.len();
        let room = self.buffer.get_mut(self.position..end);
        room.ok_or(Error::NoRoom)?.copy_from_slice(bytes);
        self.position = end;
        Ok(())
    }

    /// Writes the low bytes of a number.
    pub fn number(&mut self, value: u64, size: usize) -> Result<(), Error> {
        self.extend(&value.to_le_bytes()[..size])
    }

    /// Leaves room for bytes that [`Self::patch`] sets later.
    pub fn skip(&mut self, size: usize) -> Result<(), Error> {
        let end = self.position + size;
        self.buffer.get(..end).ok_or(Error::NoRoom)?;
        self.position = end;
        Ok(())
    }

    /// Calls `write` with a writer that has no more room than `limit`. If it returns an error, what
    /// it wrote does not count.
    pub fn attempt(
        &mut self,
        limit: usize,
        write: impl FnOnce(&mut Writer<'_>) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let room = &mut self.buffer[self.position..];
        let size = room.len().min(limit);
        let mut writer = Writer::new(&mut room[..size]);
        write(&mut writer)?;
        self.position += writer.position;
        Ok(())
    }

    /// Replaces bytes that were written before.
    pub fn patch(&mut self, position: usize, bytes: &[u8]) {
        self.buffer[position..position + bytes.len()].copy_from_slice(bytes);
    }
}

/// Returns how many bytes at the start of two slices are the same.
pub fn common_size(a: &[u8], b: &[u8]) -> usize {
    let (a_words, _) = a.as_chunks::<8>();
    let (b_words, _) = b.as_chunks::<8>();
    let same = a_words.iter().zip(b_words).take_while(|(a, b)| a == b);
    let start = 8 * same.count();
    let rest = a[start..].iter().zip(&b[start..]);
    start + rest.take_while(|(a, b)| a == b).count()
}

/// Returns how many bytes at the end of two slices are the same.
pub fn common_size_at_end(a: &[u8], b: &[u8]) -> usize {
    let bytes = a.iter().rev().zip(b.iter().rev());
    bytes.take_while(|(a, b)| a == b).count()
}
