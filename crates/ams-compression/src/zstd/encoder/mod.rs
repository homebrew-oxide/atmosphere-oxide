// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

mod bits;
mod entropy;
mod huffman;
mod matches;

use bits::BitWriter;
use entropy::{FseEncoder, Histogram};
use huffman::HuffmanEncoder;
use matches::{MAX_SEQUENCES, Matches, Sequence};

use super::{
    BLOCK_HEADER_SIZE, BLOCK_LIMIT, Format,
    entropy::{Counts, SYMBOL_COUNT},
    sequences::{
        LITERAL_LENGTH_COUNTS, LITERAL_LENGTH_LOG, LITERAL_LENGTHS, MATCH_LENGTH_COUNTS,
        MATCH_LENGTH_LOG, MATCH_LENGTHS, OFFSET_COUNTS, OFFSET_LOG,
    },
};
use crate::{Error, writer::Writer};

/// How far a match can be behind the data that it repeats. A decoder that works with a stream needs
/// a buffer of this size.
const WINDOW_SIZE: usize = 0x20_0000;

/// Returns how large the result of [`Compressor::compress`] can get, for data that does not
/// compress at all.
#[doc(alias = "ZSTD_compressBound")]
pub const fn max_compressed_size(size: usize) -> usize {
    size + size / 256 + BLOCK_LIMIT.saturating_sub(size) / 2048
}

/// Compresses data. It has 185 KiB, which can be in a `static`, and needs less than 7 KiB of stack
/// in an optimized build.
///
/// The result is about 5 percent larger than the one of the original library at its usual level,
/// which needs more than 1 MiB of memory.
#[derive(Debug)]
pub struct Compressor {
    matches: Matches,
    sequences: [Sequence; MAX_SEQUENCES],
    encoders: Encoders,
}

#[derive(Debug)]
struct Encoders {
    huffman: HuffmanEncoder,
    literal_lengths: FseEncoder<{ 1 << LITERAL_LENGTH_LOG }>,
    offsets: FseEncoder<{ 1 << OFFSET_LOG }>,
    match_lengths: FseEncoder<{ 1 << MATCH_LENGTH_LOG }>,
}

impl Compressor {
    #[allow(
        clippy::new_without_default,
        reason = "a default value would go through the stack"
    )]
    pub const fn new() -> Self {
        Self {
            matches: Matches::new(),
            sequences: [Sequence::EMPTY; MAX_SEQUENCES],
            encoders: Encoders {
                huffman: HuffmanEncoder::new(),
                literal_lengths: FseEncoder::new(),
                offsets: FseEncoder::new(),
                match_lengths: FseEncoder::new(),
            },
        }
    }

    /// Compresses the input to a frame, and returns the size of the frame.
    ///
    /// # Panics
    ///
    /// Panics if the input has 4 GiB or more.
    #[doc(alias = "CompressZstd")]
    #[doc(alias = "CompressZstdWithBic")]
    #[doc(alias = "ZSTD_compress")]
    pub fn compress(
        &mut self,
        output: &mut [u8],
        input: &[u8],
        format: Format,
    ) -> Result<usize, Error> {
        const RAW: usize = 0;
        const COMPRESSED: usize = 2;

        assert!(u32::try_from(input.len()).is_ok(), "too much data");
        self.matches.reset();
        let mut writer = Writer::new(output);
        write_frame_header(&mut writer, input.len(), format)?;
        let mut repeated = [1, 4, 8];
        let mut position = 0;
        loop {
            let mut next_repeated = repeated;
            let (count, end) =
                self.matches
                    .find(input, position, &mut next_repeated, &mut self.sequences);
            let block = &input[position..end];
            position = end;

            let header = writer.position();
            writer.skip(BLOCK_HEADER_SIZE)?;
            let limit = block.len().saturating_sub(1);
            let literals = Literals::new(block, &self.sequences[..count]);
            let written = writer.attempt(limit, |writer| {
                write_block(writer, &literals, &mut self.encoders, format)
            });
            let kind = match written {
                Ok(()) => {
                    repeated = next_repeated;
                    COMPRESSED
                }
                Err(_) => {
                    writer.extend(block)?;
                    RAW
                }
            };
            let is_last = position == input.len();
            let size = writer.position() - header - BLOCK_HEADER_SIZE;
            let fields = usize::from(is_last) | kind << 1 | size << 3;
            writer.patch(header, &fields.to_le_bytes()[..BLOCK_HEADER_SIZE]);
            if is_last {
                return Ok(writer.position());
            }
        }
    }
}

fn write_frame_header(writer: &mut Writer<'_>, size: usize, format: Format) -> Result<(), Error> {
    const SINGLE_SEGMENT: u8 = 1 << 5;
    const WINDOW: u8 = (WINDOW_SIZE.ilog2() as u8 - 10) << 3;

    writer.number(format.magic().into(), 4)?;
    // A window that is as large as the content is not stored.
    let is_single_segment = size <= WINDOW_SIZE;
    let flags = if is_single_segment { SINGLE_SEGMENT } else { 0 };
    let (size_kind, value, value_size) = match size {
        0..0x100 => (0, size, 1),
        0x100..0x1_0100 => (1, size - 0x100, 2),
        _ => (2, size, 4),
    };
    writer.push(size_kind << 6 | flags)?;
    if !is_single_segment {
        writer.push(WINDOW)?;
    }
    writer.number(value as u64, value_size)
}

/// The literals of a block. They stay where they are in the input.
struct Literals<'a> {
    block: &'a [u8],
    sequences: &'a [Sequence],
    count: usize,
    /// The number of literals after the last sequence.
    last: usize,
}

impl<'a> Literals<'a> {
    fn new(block: &'a [u8], sequences: &'a [Sequence]) -> Self {
        let repeated: usize = sequences
            .iter()
            .map(|sequence| sequence.size as usize)
            .sum();
        let count = block.len() - repeated;
        let others: usize = sequences
            .iter()
            .map(|sequence| sequence.literals as usize)
            .sum();
        Self {
            block,
            sequences,
            count,
            last: count - others,
        }
    }

    /// Returns the literals from the index `start` to `end`, beginning with the last piece.
    fn pieces(&self, start: usize, end: usize) -> impl Iterator<Item = &'a [u8]> {
        let sequences = self.sequences.iter().rev();
        let sizes = sequences.map(|sequence| (sequence.size as usize, sequence.literals as usize));
        let mut block = self.block;
        let mut index = self.count;
        core::iter::once((0, self.last))
            .chain(sizes)
            .map(move |(repeated, literals)| {
                let (rest, piece) =
                    block[..block.len() - repeated].split_at(block.len() - repeated - literals);
                block = rest;
                index -= literals;
                let clip = |place: usize| place.saturating_sub(index).min(literals);
                &piece[clip(start)..clip(end)]
            })
    }
}

fn write_block(
    writer: &mut Writer<'_>,
    literals: &Literals<'_>,
    encoders: &mut Encoders,
    format: Format,
) -> Result<(), Error> {
    huffman::write_literals(writer, literals, &mut encoders.huffman, format)?;
    let count = literals.sequences.len();
    match count {
        0..0x80 => writer.push(count as u8)?,
        _ => writer.extend(&[0x80 | (count >> 8) as u8, count as u8])?,
    }
    let Some((last, rest)) = literals.sequences.split_last() else {
        return Ok(());
    };

    let mut histograms: [Histogram; 3] = [[0; SYMBOL_COUNT]; 3];
    for sequence in literals.sequences {
        for (histogram, code) in histograms.iter_mut().zip(Code::of(sequence)) {
            histogram[code.symbol] += 1;
        }
    }
    let modes = writer.position();
    writer.skip(1)?;
    let [literal_lengths, offsets, match_lengths] = &histograms;
    let mode = [
        encoders
            .literal_lengths
            .choose(writer, literal_lengths, &LITERAL_LENGTH_COUNTS, format)?,
        encoders
            .offsets
            .choose(writer, offsets, &OFFSET_COUNTS, format)?,
        encoders
            .match_lengths
            .choose(writer, match_lengths, &MATCH_LENGTH_COUNTS, format)?,
    ];
    writer.patch(modes, &[mode[0] << 6 | mode[1] << 4 | mode[2] << 2]);

    // Everything is in the opposite order of the decoder.
    let mut bits = BitWriter::new(writer);
    let [literal_length, offset, match_length] = Code::of(last);
    let mut literal_length_state = encoders.literal_lengths.last_state(literal_length.symbol);
    let mut offset_state = encoders.offsets.last_state(offset.symbol);
    let mut match_length_state = encoders.match_lengths.last_state(match_length.symbol);
    for code in [literal_length, match_length, offset] {
        bits.write(code.rest, code.bits)?;
    }
    for sequence in rest.iter().rev() {
        let [literal_length, offset, match_length] = Code::of(sequence);
        encoders
            .offsets
            .encode(&mut offset_state, offset.symbol, &mut bits)?;
        encoders
            .match_lengths
            .encode(&mut match_length_state, match_length.symbol, &mut bits)?;
        encoders.literal_lengths.encode(
            &mut literal_length_state,
            literal_length.symbol,
            &mut bits,
        )?;
        for code in [literal_length, match_length, offset] {
            bits.write(code.rest, code.bits)?;
        }
    }
    encoders
        .match_lengths
        .finish(match_length_state, &mut bits)?;
    encoders.offsets.finish(offset_state, &mut bits)?;
    encoders
        .literal_lengths
        .finish(literal_length_state, &mut bits)?;
    bits.finish_with_mark()
}

/// A number as a symbol and the bits that are added to it.
struct Code {
    symbol: usize,
    rest: u32,
    bits: u32,
}

impl Code {
    /// Returns the codes for the number of literals, the offset and the size of the match.
    fn of(sequence: &Sequence) -> [Self; 3] {
        let offset_bits = sequence.offset_value.ilog2();
        [
            Self::length(sequence.literals, &LITERAL_LENGTHS),
            Self {
                symbol: offset_bits as usize,
                rest: sequence.offset_value - (1 << offset_bits),
                bits: offset_bits,
            },
            Self::length(sequence.size, &MATCH_LENGTHS),
        ]
    }

    fn length(length: u32, lengths: &[(u32, u8)]) -> Self {
        let symbol = lengths.partition_point(|(first, _)| *first <= length) - 1;
        let (first, bits) = lengths[symbol];
        Self {
            symbol,
            rest: length - first,
            bits: bits.into(),
        }
    }
}

impl<const SIZE: usize> FseEncoder<SIZE> {
    /// Builds the table that needs the least room for the values, and writes it. Returns how it is
    /// stored.
    fn choose(
        &mut self,
        writer: &mut Writer<'_>,
        histogram: &Histogram,
        predefined: &Counts,
        format: Format,
    ) -> Result<u8, Error> {
        const PREDEFINED: u8 = 0;
        const SINGLE: u8 = 1;
        const STORED: u8 = 2;

        let predefined_cost = predefined.cost(histogram);
        let mut used = (0..SYMBOL_COUNT).filter(|symbol| histogram[*symbol] > 0);
        let first = used.next().expect("there are sequences");
        if used.next().is_none() {
            if predefined_cost > u64::from(u8::BITS) {
                self.build(&Counts::single(first));
                writer.push(first as u8)?;
                return Ok(SINGLE);
            }
        } else {
            let counts = Counts::scaled(histogram, SIZE.ilog2());
            let saved = predefined_cost.saturating_sub(counts.cost(histogram)) / 8;
            let written = writer.attempt(saved as usize, |writer| counts.write(writer, format));
            if written.is_ok() {
                self.build(&counts);
                return Ok(STORED);
            }
        }
        self.build(predefined);
        Ok(PREDEFINED)
    }
}
