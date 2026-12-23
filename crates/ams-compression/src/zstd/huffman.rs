// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Literals and their Huffman code.

use super::{
    BLOCK_LIMIT, Format,
    bits::BitReader,
    entropy::{Counts, FseTable, State},
    number, take, take_byte,
};
use crate::Error;

const MAX_LOG: u32 = 12;
const SIZE: usize = 1 << MAX_LOG;

/// The decoding table of a Huffman code.
#[derive(Debug)]
pub struct HuffmanTable {
    /// The symbol in the low byte, and the size of its code in the high byte.
    entries: [u16; SIZE],
    /// The size of the longest code, or zero if there is no code yet.
    log: u32,
}

impl HuffmanTable {
    pub const fn new() -> Self {
        Self {
            entries: [0; SIZE],
            log: 0,
        }
    }

    pub fn reset(&mut self) {
        self.log = 0;
    }

    /// Reads the code at the start of `data`, and removes it from there.
    fn parse(&mut self, data: &mut &[u8], format: Format) -> Result<(), Error> {
        const FIRST_DIRECT: u8 = 128;

        let mut weights = [0; 256];
        let header = take_byte(data)?;
        let count = if header >= FIRST_DIRECT {
            let count = usize::from(header - FIRST_DIRECT) + 1;
            let bytes = take(data, count.div_ceil(2))?;
            for (weights, byte) in weights.chunks_mut(2).zip(bytes) {
                weights.copy_from_slice(&[byte >> 4, byte & 0xF]);
            }
            // The last half of a byte has no meaning if the count is odd.
            weights[count] = 0;
            count
        } else {
            decode_weights(take(data, header.into())?, format, &mut weights)?
        };
        self.build(&mut weights, count)
    }

    /// Builds the table from the weights of the first `count` symbols. The weight of the last
    /// symbol follows from the others.
    fn build(&mut self, weights: &mut [u8; 256], count: usize) -> Result<(), Error> {
        let mut starts = [0_u16; MAX_LOG as usize + 2];
        let mut total = 0;
        for &weight in &weights[..count] {
            if u32::from(weight) > MAX_LOG {
                return Err(Error::Corrupted);
            }
            total += (1_u32 << weight) >> 1;
        }
        let log = total.checked_ilog2().ok_or(Error::Corrupted)? + 1;
        let rest = (1 << log) - total;
        if log > MAX_LOG || !rest.is_power_of_two() {
            return Err(Error::Corrupted);
        }
        weights[count] = rest.ilog2() as u8 + 1;
        let weights = &weights[..=count];

        // The table begins with the longest codes, which have the lowest weight.
        for &weight in weights {
            starts[usize::from(weight) + 1] += (1 << weight) >> 1;
        }
        if starts[2] == 0 {
            return Err(Error::Corrupted);
        }
        for weight in 1..starts.len() {
            starts[weight] += starts[weight - 1];
        }
        for (symbol, &weight) in weights.iter().enumerate() {
            if weight != 0 {
                let size = 1 << (weight - 1);
                let start = usize::from(starts[usize::from(weight)]);
                let code_size = log + 1 - u32::from(weight);
                self.entries[start..start + size].fill((code_size as u16) << 8 | symbol as u16);
                starts[usize::from(weight)] += size as u16;
            }
        }
        self.log = log;
        Ok(())
    }

    fn decode(&self, reader: &mut BitReader<'_>, output: &mut [u8]) {
        // So many codes are always in the window.
        for bytes in output.chunks_mut((57 / MAX_LOG) as usize) {
            let mut window = reader.window();
            let mut used = 0;
            for byte in bytes {
                let entry = self.entries[(window >> (64 - self.log)) as usize % SIZE];
                *byte = entry as u8;
                let size = u32::from(entry >> 8);
                window <<= size;
                used += size;
            }
            reader.skip(used);
        }
    }
}

/// Decodes weights that are compressed, and returns their number.
fn decode_weights(
    mut data: &[u8],
    format: Format,
    weights: &mut [u8; 256],
) -> Result<usize, Error> {
    const TABLE_SIZE: usize = 1 << 6;

    let counts = Counts::parse(&mut data, format, MAX_LOG as usize + 1)?;
    let mut table = FseTable::<TABLE_SIZE>::new();
    table.build(&counts)?;
    let mut reader = BitReader::new(data)?;
    let mut state = State::new(&table, &mut reader);
    let mut other = State::new(&table, &mut reader);
    // The last symbol is not stored, so there is room for one less.
    for (index, weight) in weights[..254].iter_mut().enumerate() {
        *weight = state.symbol();
        state.advance(&mut reader);
        core::mem::swap(&mut state, &mut other);
        if reader.is_past_end() {
            weights[index + 1] = state.symbol();
            return Ok(index + 2);
        }
    }
    Err(Error::Corrupted)
}

/// The literals of a block that were not read yet.
#[derive(Debug)]
pub struct Literals<'a> {
    source: Source<'a>,
    left: usize,
}

#[derive(Debug)]
enum Source<'a> {
    Raw(&'a [u8]),
    Repeated(u8),
    Compressed {
        table: &'a HuffmanTable,
        streams: [BitReader<'a>; 4],
        index: usize,
        /// The number of literals in every stream but the last.
        stream_size: usize,
        left_in_stream: usize,
    },
}

impl<'a> Literals<'a> {
    /// Reads the header of the literals at the start of a block, and removes the literals from the
    /// block.
    pub fn parse(
        block: &mut &'a [u8],
        format: Format,
        table: &'a mut HuffmanTable,
    ) -> Result<Self, Error> {
        let first = number(block, 1)?;
        let size_format = first >> 2 & 3;
        if first & 3 < 2 {
            let (header_size, shift) = match size_format {
                1 => (2, 4),
                3 => (3, 4),
                _ => (1, 3),
            };
            let header = number(take(block, header_size)?, header_size)?;
            let left = (header >> shift) as usize;
            let source = match first & 3 {
                0 => Source::Raw(take(block, left)?),
                _ => Source::Repeated(take_byte(block)?),
            };
            return Self::new(source, left);
        }

        let (header_size, bits) = match size_format {
            0 | 1 => (3, 10),
            2 => (4, 14),
            _ => (5, 18),
        };
        let header = number(take(block, header_size)?, header_size)? >> 4;
        let mask = (1 << bits) - 1;
        let left = (header & mask) as usize;
        let size = (header >> bits & mask) as usize;
        let mut data = take(block, size)?;
        if first & 3 == 2 {
            table.parse(&mut data, format)?;
        } else if table.log == 0 {
            return Err(Error::Corrupted);
        }

        let mut streams = [BitReader::EMPTY; 4];
        let stream_size = if size_format == 0 {
            streams[0] = BitReader::new(data)?;
            left
        } else {
            const MIN_SIZE: usize = 6;
            if left < MIN_SIZE {
                return Err(Error::Corrupted);
            }
            let sizes = take(&mut data, 6)?;
            let (sizes, _) = sizes.as_chunks();
            for (stream, size) in streams.iter_mut().zip(sizes) {
                let size = usize::from(u16::from_le_bytes(*size));
                *stream = BitReader::new(take(&mut data, size)?)?;
            }
            streams[3] = BitReader::new(data)?;
            left.div_ceil(4)
        };
        let source = Source::Compressed {
            table,
            streams,
            index: 0,
            stream_size,
            left_in_stream: stream_size,
        };
        Self::new(source, left)
    }

    fn new(source: Source<'a>, left: usize) -> Result<Self, Error> {
        match left <= BLOCK_LIMIT {
            true => Ok(Self { source, left }),
            false => Err(Error::Corrupted),
        }
    }

    /// Writes the next literals to `position` in the output, and moves the position.
    pub fn read(
        &mut self,
        output: &mut [u8],
        position: &mut usize,
        size: usize,
    ) -> Result<(), Error> {
        self.left = self.left.checked_sub(size).ok_or(Error::Corrupted)?;
        let end = *position + size;
        let mut output = output.get_mut(*position..end).ok_or(Error::NoRoom)?;
        *position = end;
        match &mut self.source {
            Source::Raw(data) => {
                let (now, later) = data.split_at(size);
                output.copy_from_slice(now);
                *data = later;
            }
            Source::Repeated(byte) => output.fill(*byte),
            Source::Compressed {
                table,
                streams,
                index,
                stream_size,
                left_in_stream,
            } => {
                while !output.is_empty() {
                    if *left_in_stream == 0 {
                        *index += 1;
                        *left_in_stream = *stream_size;
                    }
                    let count = output.len().min(*left_in_stream);
                    let (now, later) = output.split_at_mut(count);
                    table.decode(&mut streams[*index], now);
                    *left_in_stream -= count;
                    output = later;
                }
            }
        }
        Ok(())
    }

    /// Writes the literals that are left, and checks that the streams end with them.
    pub fn finish(mut self, output: &mut [u8], position: &mut usize) -> Result<(), Error> {
        self.read(output, position, self.left)?;
        match self.source {
            Source::Compressed { streams, .. } => streams.iter().try_for_each(BitReader::finish),
            _ => Ok(()),
        }
    }
}
