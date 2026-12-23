// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Streams of bits that are read from the end to the start.

use crate::Error;

/// Reads a stream backwards. The highest set bit of the last byte marks the end of the stream.
#[derive(Clone, Copy, Debug)]
pub struct BitReader<'a> {
    data: &'a [u8],
    /// The number of bits that are left. It is negative if more bits were read than there are.
    left: isize,
}

impl<'a> BitReader<'a> {
    pub const EMPTY: Self = Self { data: &[], left: 0 };

    pub fn new(data: &'a [u8]) -> Result<Self, Error> {
        match data.last() {
            None | Some(0) => Err(Error::Corrupted),
            Some(last) => Ok(Self {
                data,
                left: data.len() as isize * 8 - last.leading_zeros() as isize - 1,
            }),
        }
    }

    /// Returns the next bits, with the first one at the top. At least 57 bits are valid. Bits in
    /// front of the stream are zero.
    pub fn window(&self) -> u64 {
        let left = self.left.max(0) as usize;
        let end = left.div_ceil(8);
        let data = &self.data[..end];
        let word = match data.last_chunk() {
            Some(word) => u64::from_le_bytes(*word),
            None => {
                let mut word = [0; 8];
                word[8 - end..].copy_from_slice(data);
                u64::from_le_bytes(word)
            }
        };
        word << (end * 8 - left)
    }

    pub fn skip(&mut self, count: u32) {
        self.left -= count as isize;
    }

    /// Reads up to 57 bits.
    pub fn read(&mut self, count: u32) -> u64 {
        let bits = (self.window() >> 1) >> (63 - count);
        self.skip(count);
        bits
    }

    /// Returns whether more bits were read than there are.
    pub fn is_past_end(&self) -> bool {
        self.left < 0
    }

    /// Checks that every bit was read.
    pub fn finish(&self) -> Result<(), Error> {
        match self.left {
            0 => Ok(()),
            _ => Err(Error::Corrupted),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_from_the_end() {
        let mut data = [0; 12];
        data[..8].copy_from_slice(&0x0123_4567_89AB_CDEF_u64.to_le_bytes());
        data[8..].copy_from_slice(&[0x5A, 0, 0xFF, 0b0001_0110]);
        let mut reader = BitReader::new(&data).unwrap();
        assert_eq!(reader.read(0), 0);
        assert_eq!(reader.read(4), 0b0110);
        assert_eq!(reader.read(12), 0xFF0);
        assert_eq!(reader.read(12), 0x05A);
        assert_eq!(reader.read(57), 0x0123_4567_89AB_CDEF >> 7);
        assert_eq!(reader.read(7), 0x6F);
        assert!(reader.finish().is_ok());
        assert_eq!(reader.read(3), 0);
        assert!(reader.is_past_end());
        assert!(reader.finish().is_err());
    }

    #[test]
    fn needs_a_mark_at_the_end() {
        assert!(BitReader::new(&[]).is_err());
        assert!(BitReader::new(&[1, 0]).is_err());
        assert!(BitReader::new(&[1]).unwrap().finish().is_ok());
    }
}
