// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The sequences of a block, which say where literals and repeated data go.

use super::{
    Format,
    bits::BitReader,
    entropy::{Counts, FseTable, State},
    take_byte,
};
use crate::Error;

pub const LITERAL_LENGTH_LOG: u32 = 9;
pub const OFFSET_LOG: u32 = 8;
pub const MATCH_LENGTH_LOG: u32 = 9;

const LITERAL_LENGTH_SYMBOLS: usize = 36;
const OFFSET_SYMBOLS: usize = 32;
const MATCH_LENGTH_SYMBOLS: usize = 53;

pub static LITERAL_LENGTH_COUNTS: Counts = Counts::new(
    6,
    &[
        4, 3, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 1, 1, 1, 2, 2, 2, 2, 2, 2, 2, 2, 2, 3, 2, 1, 1, 1,
        1, 1, -1, -1, -1, -1,
    ],
);
pub static OFFSET_COUNTS: Counts = Counts::new(
    5,
    &[
        1, 1, 1, 1, 1, 1, 2, 2, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, -1, -1, -1, -1, -1,
    ],
);
pub static MATCH_LENGTH_COUNTS: Counts = Counts::new(
    6,
    &[
        1, 4, 3, 2, 2, 2, 2, 2, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
        1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, -1, -1, -1, -1, -1, -1, -1,
    ],
);

/// The bits that are added to the smallest length of a symbol.
const fn lengths<const COUNT: usize>(first: u32, single: usize, bits: &[u8]) -> [(u32, u8); COUNT] {
    let mut lengths = [(0, 0); COUNT];
    let mut length = first;
    let mut symbol = 0;
    while symbol < COUNT {
        let bits = if symbol < single {
            0
        } else {
            bits[symbol - single]
        };
        lengths[symbol] = (length, bits);
        length += 1 << bits;
        symbol += 1;
    }
    lengths
}

pub static LITERAL_LENGTHS: [(u32, u8); LITERAL_LENGTH_SYMBOLS] = lengths(
    0,
    16,
    &[
        1, 1, 1, 1, 2, 2, 3, 3, 4, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16,
    ],
);
pub static MATCH_LENGTHS: [(u32, u8); MATCH_LENGTH_SYMBOLS] = lengths(
    3,
    32,
    &[
        1, 1, 1, 1, 2, 2, 3, 3, 4, 4, 5, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16,
    ],
);

/// A piece of the output.
#[derive(Clone, Copy, Debug)]
pub struct Sequence {
    /// The number of literals.
    pub literals: usize,
    /// How far the repeated data is behind the end of the literals.
    pub offset: usize,
    /// The size of the repeated data.
    pub size: usize,
}

/// The sequences that were not read yet.
#[derive(Debug)]
pub struct Sequences<'a> {
    reader: BitReader<'a>,
    left: usize,
    literal_length: State<'a>,
    offset: State<'a>,
    match_length: State<'a>,
}

impl<'a> Sequences<'a> {
    /// Reads the header of the sequences. A block can have none.
    pub fn parse(
        mut data: &'a [u8],
        format: Format,
        literal_lengths: &'a mut FseTable<{ 1 << LITERAL_LENGTH_LOG }>,
        offsets: &'a mut FseTable<{ 1 << OFFSET_LOG }>,
        match_lengths: &'a mut FseTable<{ 1 << MATCH_LENGTH_LOG }>,
    ) -> Result<Option<Self>, Error> {
        let mut byte = || take_byte(&mut data).map(usize::from);
        let left = match byte()? {
            first @ 0..0x80 => first,
            first @ 0x80..0xFF => (first - 0x80) << 8 | byte()?,
            _ => (byte()? | byte()? << 8) + 0x7F00,
        };
        if left == 0 {
            return match data.is_empty() {
                true => Ok(None),
                false => Err(Error::Corrupted),
            };
        }

        let modes = take_byte(&mut data)?;
        if modes & 3 != 0 {
            return Err(Error::Corrupted);
        }
        let mut read = TableReader { data, format };
        read.table(
            modes >> 6,
            literal_lengths,
            LITERAL_LENGTH_SYMBOLS,
            &LITERAL_LENGTH_COUNTS,
        )?;
        read.table(modes >> 4, offsets, OFFSET_SYMBOLS, &OFFSET_COUNTS)?;
        read.table(
            modes >> 2,
            match_lengths,
            MATCH_LENGTH_SYMBOLS,
            &MATCH_LENGTH_COUNTS,
        )?;

        let mut reader = BitReader::new(read.data)?;
        Ok(Some(Self {
            literal_length: State::new(literal_lengths, &mut reader),
            offset: State::new(offsets, &mut reader),
            match_length: State::new(match_lengths, &mut reader),
            left,
            reader,
        }))
    }

    /// Returns the next sequence.
    pub fn next(&mut self, repeated_offsets: &mut [usize; 3]) -> Result<Option<Sequence>, Error> {
        let reader = &mut self.reader;
        if self.left == 0 {
            reader.finish()?;
            return Ok(None);
        }

        let offset_bits = u32::from(self.offset.symbol());
        let offset = (1 << offset_bits) + reader.read(offset_bits) as usize;
        let mut length = |lengths: &[(u32, u8)], state: &State<'_>| {
            let (base, bits) = lengths[usize::from(state.symbol())];
            base as usize + reader.read(bits.into()) as usize
        };
        let size = length(&MATCH_LENGTHS, &self.match_length);
        let literals = length(&LITERAL_LENGTHS, &self.literal_length);
        let offset = resolve_offset(offset, literals, repeated_offsets);

        self.left -= 1;
        if self.left != 0 {
            self.literal_length.advance(reader);
            self.match_length.advance(reader);
            self.offset.advance(reader);
        }
        if reader.is_past_end() {
            return Err(Error::Corrupted);
        }
        Ok(Some(Sequence {
            literals,
            offset,
            size,
        }))
    }
}

/// Small values stand for one of the last three offsets.
pub fn resolve_offset(value: usize, literals: usize, repeated: &mut [usize; 3]) -> usize {
    if value > 3 {
        *repeated = [value - 3, repeated[0], repeated[1]];
    } else {
        // Without literals, the last offset would continue the sequence before. The values stand
        // for other offsets then.
        match value - 1 + usize::from(literals == 0) {
            0 => {}
            1 => repeated.swap(0, 1),
            2 => repeated.rotate_right(1),
            // Zero is an error that is found when the data is copied.
            _ => *repeated = [repeated[0] - 1, repeated[0], repeated[1]],
        }
    }
    repeated[0]
}

struct TableReader<'a> {
    data: &'a [u8],
    format: Format,
}

impl TableReader<'_> {
    fn table<const SIZE: usize>(
        &mut self,
        mode: u8,
        table: &mut FseTable<SIZE>,
        symbols: usize,
        predefined: &Counts,
    ) -> Result<(), Error> {
        match mode & 3 {
            0 => table.build(predefined),
            1 => {
                let symbol = take_byte(&mut self.data)?;
                if usize::from(symbol) >= symbols {
                    return Err(Error::Corrupted);
                }
                table.build_single(symbol);
                Ok(())
            }
            2 => table.build(&Counts::parse(&mut self.data, self.format, symbols)?),
            _ if table.is_valid() => Ok(()),
            _ => Err(Error::Corrupted),
        }
    }
}
