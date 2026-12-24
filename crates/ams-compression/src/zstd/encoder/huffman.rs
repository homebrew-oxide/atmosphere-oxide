// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Literals and their Huffman code.

use super::{
    Literals,
    bits::BitWriter,
    entropy::{FseEncoder, Histogram},
};
use crate::{
    Error,
    writer::Writer,
    zstd::{
        Format,
        entropy::{Counts, SYMBOL_COUNT},
    },
};

/// The size of the longest code that the format allows.
const MAX_LOG: u32 = 11;

/// The code of every byte.
#[derive(Debug)]
pub struct HuffmanEncoder {
    codes: [u16; 256],
    /// The sizes of the codes, or zero for bytes without one.
    sizes: [u8; 256],
    /// The size of the longest code.
    log: u32,
}

impl HuffmanEncoder {
    pub const fn new() -> Self {
        Self {
            codes: [0; 256],
            sizes: [0; 256],
            log: 0,
        }
    }

    /// Makes the code for data with two different bytes or more.
    fn build(&mut self, histogram: &[u32; 256]) {
        let mut symbols = core::array::from_fn::<_, 256, _>(|symbol| symbol as u8);
        symbols.sort_unstable_by_key(|symbol| histogram[usize::from(*symbol)]);
        let count = |symbol: &u8| histogram[usize::from(*symbol)];
        let unused = symbols.partition_point(|symbol| count(symbol) == 0);
        let symbols = &symbols[unused..];
        let mut sizes = [0; 256];
        let sizes = &mut sizes[..symbols.len()];
        for (size, symbol) in sizes.iter_mut().zip(symbols) {
            *size = count(symbol);
        }
        code_sizes(sizes);

        self.sizes.fill(0);
        for (symbol, size) in symbols.iter().zip(&*sizes) {
            self.sizes[usize::from(*symbol)] = *size as u8;
        }
        self.log = sizes[0];
        // The longest codes come first, in the order of the bytes.
        let mut next = 0_u32;
        for size in (1..=self.log).rev() {
            for (code, _) in self
                .codes
                .iter_mut()
                .zip(&self.sizes)
                .filter(|(_, code_size)| u32::from(**code_size) == size)
            {
                *code = (next >> (self.log - size)) as u16;
                next += 1 << (self.log - size);
            }
        }
    }

    /// Writes a code in the form of weights, which are larger for shorter codes.
    fn write(&self, writer: &mut Writer<'_>, format: Format) -> Result<(), Error> {
        const MAX_DIRECT: usize = 128;

        // The last weight follows from the others.
        let count = self.sizes.iter().rposition(|size| *size != 0);
        let count = count.expect("there are codes");
        let mut weights = self.sizes;
        for weight in weights.iter_mut().filter(|size| **size != 0) {
            *weight = (self.log + 1) as u8 - *weight;
        }
        let weights = &weights[..count];

        let direct_size = match count <= MAX_DIRECT {
            true => count.div_ceil(2),
            false => usize::MAX,
        };
        let header = writer.position();
        let compressed = writer.attempt(direct_size.min(MAX_DIRECT), |writer| {
            writer.push(0)?;
            write_weights(writer, weights, format)?;
            let size = writer.position() - 1;
            writer.patch(0, &[size as u8]);
            Ok(())
        });
        if compressed.is_ok() || direct_size == usize::MAX {
            return compressed;
        }
        debug_assert_eq!(writer.position(), header);
        writer.push((MAX_DIRECT - 1 + count) as u8)?;
        for pair in weights.chunks(2) {
            writer.push(pair[0] << 4 | pair.get(1).copied().unwrap_or(0))?;
        }
        Ok(())
    }

    /// Writes a stream of literals, which come from the last to the first one.
    fn encode<'c>(
        &self,
        writer: &mut Writer<'_>,
        literals: impl Iterator<Item = &'c [u8]>,
    ) -> Result<(), Error> {
        let mut bits = BitWriter::new(writer);
        for byte in literals.flat_map(|literals| literals.iter().rev()) {
            let index = usize::from(*byte);
            bits.write(self.codes[index].into(), self.sizes[index].into())?;
        }
        bits.finish_with_mark()
    }
}

/// Replaces the numbers of symbols, from the smallest to the largest one, by the sizes of their
/// codes. The result begins with the longest code.
///
/// This is the algorithm of Moffat and Katajainen, which needs no other memory. Codes that are too
/// long are cut, and others get longer until all have room.
fn code_sizes(values: &mut [u32]) {
    let count = values.len();
    // First every place gets the index of its parent in the tree.
    values[0] += values[1];
    let (mut root, mut leaf) = (0, 2);
    for next in 1..count - 1 {
        let mut sum = 0;
        for _ in 0..2 {
            if leaf >= count || (root < next && values[root] < values[leaf]) {
                sum += values[root];
                values[root] = next as u32;
                root += 1;
            } else {
                sum += values[leaf];
                leaf += 1;
            }
        }
        values[next] = sum;
    }
    // Then the depth of the inner nodes, and with it the number of leaves at each depth.
    values[count - 2] = 0;
    for next in (0..count - 2).rev() {
        values[next] = values[values[next] as usize] + 1;
    }
    let mut inner = count - 1;
    let mut next = count;
    let (mut places, mut depth) = (1, 0);
    while places > 0 {
        let mut used = 0;
        while inner > 0 && values[inner - 1] == depth {
            used += 1;
            inner -= 1;
        }
        for _ in used..places {
            next -= 1;
            values[next] = depth.min(MAX_LOG);
        }
        places = 2 * used;
        depth += 1;
    }

    // A code takes a part of all combinations of bits that depends on its size.
    let share = |size: u32| 1_i32 << (MAX_LOG - size);
    let mut left = share(0) - values.iter().map(|size| share(*size)).sum::<i32>();
    while left < 0 {
        let size = values.iter_mut().find(|size| **size < MAX_LOG);
        let size = size.expect("there are fewer symbols than codes");
        *size += 1;
        left += share(*size);
    }
    for size in values.iter_mut().rev() {
        while left > 0 && share(*size) <= left {
            left -= share(*size);
            *size -= 1;
        }
    }
    values.sort_unstable_by(|a, b| b.cmp(a));
}

/// Compresses weights. The decoder finds the end because it reads more bits than there are.
fn write_weights(writer: &mut Writer<'_>, weights: &[u8], format: Format) -> Result<(), Error> {
    const TABLE_LOG: u32 = 6;

    let mut histogram: Histogram = [0; SYMBOL_COUNT];
    for weight in weights {
        histogram[usize::from(*weight)] += 1;
    }
    let used = histogram.iter().filter(|count| **count > 0).count();
    if used < 2 {
        return Err(Error::NoRoom);
    }
    let counts = Counts::scaled(&histogram, TABLE_LOG);
    counts.write(writer, format)?;
    let mut encoder = FseEncoder::<{ 1 << TABLE_LOG }>::new();
    encoder.build(&counts);

    // The weights alternate between two states.
    let mut bits = BitWriter::new(writer);
    let (rest, last) = weights.split_at(weights.len() - 2);
    let mut states = [0; 2];
    for (index, weight) in last.iter().enumerate() {
        states[(rest.len() + index) % 2] = encoder.last_state(usize::from(*weight));
    }
    for (index, weight) in rest.iter().enumerate().rev() {
        encoder.encode(&mut states[index % 2], usize::from(*weight), &mut bits)?;
    }
    encoder.finish(states[1], &mut bits)?;
    encoder.finish(states[0], &mut bits)?;
    bits.finish_with_mark()
}

/// Writes the section with the literals of a block.
pub fn write_literals(
    writer: &mut Writer<'_>,
    literals: &Literals<'_>,
    encoder: &mut HuffmanEncoder,
    format: Format,
) -> Result<(), Error> {
    /// With less literals, the code is larger than what it saves.
    const MIN_COUNT: usize = 32;
    const RAW: u64 = 0;
    const REPEATED: u64 = 1;

    let count = literals.count;
    let mut histogram = [0; 256];
    for byte in literals.pieces(0, count).flatten() {
        histogram[usize::from(*byte)] += 1;
    }
    let is_repeated = count > 1 && histogram.iter().any(|sum| *sum as usize == count);
    if count >= MIN_COUNT && !is_repeated {
        encoder.build(&histogram);
        let written = writer.attempt(count, |writer| {
            write_compressed(writer, literals, encoder, format)
        });
        if written.is_ok() {
            return Ok(());
        }
    }

    let kind = if is_repeated { REPEATED } else { RAW };
    let count_bits = count as u64;
    match count {
        0..0x20 => writer.number(kind | count_bits << 3, 1)?,
        0x20..0x1000 => writer.number(kind | 1 << 2 | count_bits << 4, 2)?,
        _ => writer.number(kind | 3 << 2 | count_bits << 4, 3)?,
    }
    if is_repeated {
        let piece = literals.pieces(0, count).find(|piece| !piece.is_empty());
        return writer.push(piece.expect("there are literals")[0]);
    }
    // The pieces come from the last one, so each has to know its place.
    let mut end = count;
    let start = writer.position();
    writer.skip(count)?;
    for piece in literals.pieces(0, count) {
        end -= piece.len();
        writer.patch(start + end, piece);
    }
    Ok(())
}

fn write_compressed(
    writer: &mut Writer<'_>,
    literals: &Literals<'_>,
    encoder: &HuffmanEncoder,
    format: Format,
) -> Result<(), Error> {
    /// With less literals, one stream is better than four.
    const MIN_STREAMS_COUNT: usize = 256;
    const COMPRESSED: u64 = 2;

    let count = literals.count;
    let (size_format, header_size, bits) = match count {
        0..MIN_STREAMS_COUNT => (0, 3, 10),
        MIN_STREAMS_COUNT..0x400 => (1, 3, 10),
        0x400..0x4000 => (2, 4, 14),
        _ => (3, 5, 18),
    };
    writer.skip(header_size)?;
    encoder.write(writer, format)?;
    if size_format == 0 {
        encoder.encode(writer, literals.pieces(0, count))?;
    } else {
        // The sizes of all streams but the last one are in front of them.
        let sizes = writer.position();
        writer.skip(6)?;
        let stream_count = count.div_ceil(4);
        for index in 0..4 {
            let start = writer.position();
            let first = index * stream_count;
            let end = count.min(first + stream_count);
            encoder.encode(writer, literals.pieces(first, end))?;
            if index < 3 {
                let size = (writer.position() - start) as u16;
                writer.patch(sizes + 2 * index, &size.to_le_bytes());
            }
        }
    }
    let size = (writer.position() - header_size) as u64;
    let header = COMPRESSED | size_format << 2 | (count as u64) << 4 | size << (4 + bits);
    writer.patch(0, &header.to_le_bytes()[..header_size]);
    Ok(())
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use ams_util::TinyMt;
    use std::vec::Vec;

    #[test]
    fn codes_are_complete_and_short() {
        let mut random = TinyMt::from_seed(1);
        for round in 0..2000 {
            let count = 2 + random.next_u32() as usize % 255;
            let mut values: Vec<u32> = (0..count)
                .map(|_| 1 + (random.next_u32() >> (round % 32)) % 100_000)
                .collect();
            values.sort_unstable();
            code_sizes(&mut values);
            assert!(values.is_sorted_by(|a, b| a >= b));
            assert!(values.iter().all(|size| (1..=MAX_LOG).contains(size)));
            let sum: u32 = values.iter().map(|size| 1 << (MAX_LOG - size)).sum();
            assert_eq!(sum, 1 << MAX_LOG);
        }
        let mut fibonacci: Vec<u32> = std::vec![1, 1];
        while fibonacci.len() < 30 {
            fibonacci.push(fibonacci[fibonacci.len() - 1] + fibonacci[fibonacci.len() - 2]);
        }
        code_sizes(&mut fibonacci);
        assert_eq!(fibonacci[29], 1);
    }

    #[test]
    fn short_codes_are_optimal() {
        let mut values = [1, 1, 2, 3, 5];
        code_sizes(&mut values);
        assert_eq!(values, [4, 4, 3, 2, 1]);
        let mut values = [5, 5, 5, 5];
        code_sizes(&mut values);
        assert_eq!(values, [2; 4]);
        let mut values = [1, 9];
        code_sizes(&mut values);
        assert_eq!(values, [1; 2]);
    }
}
