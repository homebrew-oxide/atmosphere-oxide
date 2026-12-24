// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use crate::{Error, writer::Writer};

/// Writes a stream of bits, which the decoder reads from the end.
pub struct BitWriter<'a, 'b> {
    writer: &'a mut Writer<'b>,
    bits: u64,
    count: u32,
}

impl<'a, 'b> BitWriter<'a, 'b> {
    pub fn new(writer: &'a mut Writer<'b>) -> Self {
        Self {
            writer,
            bits: 0,
            count: 0,
        }
    }

    /// Writes up to 32 bits.
    pub fn write(&mut self, value: u32, count: u32) -> Result<(), Error> {
        self.bits |= u64::from(value) << self.count;
        self.count += count;
        if self.count >= 32 {
            self.writer.number(self.bits, 4)?;
            self.bits >>= 32;
            self.count -= 32;
        }
        Ok(())
    }

    /// Fills the last byte with zeros.
    pub fn finish(self) -> Result<(), Error> {
        self.writer
            .number(self.bits, self.count.div_ceil(8) as usize)
    }

    /// Writes the mark that tells the decoder where the stream ends.
    pub fn finish_with_mark(mut self) -> Result<(), Error> {
        self.write(1, 1)?;
        self.finish()
    }
}
