// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The search for data that repeats.

use super::{BLOCK_LIMIT, WINDOW_SIZE};
use crate::{
    writer::{common_size, common_size_at_end},
    zstd::sequences::resolve_offset,
};

const HASH_LOG: u32 = 14;

/// The number of sequences in a block. A block that needs more of them ends early.
pub const MAX_SEQUENCES: usize = 0x1000;

/// Literals, and repeated data after them.
#[derive(Clone, Copy, Debug)]
pub struct Sequence {
    pub literals: u32,
    /// The offset plus three, or up to three for one of the last offsets.
    pub offset_value: u32,
    pub size: u32,
}

impl Sequence {
    pub const EMPTY: Self = Self {
        literals: 0,
        offset_value: 0,
        size: 0,
    };
}

/// One more than the last position of each hash, or zero.
type Positions = [u32; 1 << HASH_LOG];

/// Remembers where data was seen.
#[derive(Debug)]
pub struct Matches {
    /// For eight bytes, which find long matches.
    long: Positions,
    /// For five bytes.
    short: Positions,
}

impl Matches {
    pub const fn new() -> Self {
        Self {
            long: [0; 1 << HASH_LOG],
            short: [0; 1 << HASH_LOG],
        }
    }

    pub fn reset(&mut self) {
        self.long.fill(0);
        self.short.fill(0);
    }

    /// Finds the sequences of the block that begins at `start`. Returns their number and the end of
    /// the block.
    pub fn find(
        &mut self,
        input: &[u8],
        start: usize,
        repeated: &mut [usize; 3],
        sequences: &mut [Sequence; MAX_SEQUENCES],
    ) -> (usize, usize) {
        let input = &input[..input.len().min(start + BLOCK_LIMIT)];
        let mut position = start;
        // The literals that belong to no sequence begin here.
        let mut literals = start;
        let mut sequences = sequences.iter_mut();
        while position + 1 + LONG_SIZE <= input.len() {
            let Some((found, candidate)) = self.search(input, position, repeated[0]) else {
                // Data that does not repeat for a while is skipped faster and faster.
                position += 1 + (position - literals) / 256;
                continue;
            };
            let offset = found - candidate;
            let before = common_size_at_end(&input[..candidate], &input[literals..found]);
            let begin = found - before;
            let size = before + common_size(&input[candidate..], &input[found..]);
            let Some(sequence) = sequences.next() else {
                return (MAX_SEQUENCES, literals);
            };
            *sequence = new_sequence(begin - literals, offset, size, repeated);
            literals = begin + size;
            for position in [position + 2, literals - 2] {
                self.insert(input, position);
            }

            // Data often goes on with the offset before the last one.
            while let Some(size) = match_size(input, literals, repeated[1])
                && let Some(sequence) = sequences.next()
            {
                self.insert(input, literals);
                *sequence = new_sequence(0, repeated[1], size, repeated);
                literals += size;
            }
            position = literals;
        }
        (MAX_SEQUENCES - sequences.len(), input.len())
    }

    /// Looks for a match at the position or the one after it. Returns where the match is, and where
    /// the same data was before.
    fn search(&mut self, input: &[u8], position: usize, repeated: usize) -> Option<(usize, usize)> {
        let long = replace(&mut self.long, long_hash(input, position), position);
        let short = replace(&mut self.short, short_hash(input, position), position);
        let next = position + 1;
        if match_size(input, next, repeated).is_some() {
            return Some((next, next - repeated));
        }
        if let Some(long) = long.filter(|long| is_match::<LONG_SIZE>(input, *long, position)) {
            return Some((position, long));
        }
        let short = short.filter(|short| is_match::<MIN_SIZE>(input, *short, position))?;
        let long = replace(&mut self.long, long_hash(input, next), next);
        match long.filter(|long| is_match::<LONG_SIZE>(input, *long, next)) {
            Some(long) => Some((next, long)),
            None => Some((position, short)),
        }
    }

    fn insert(&mut self, input: &[u8], position: usize) {
        if position + LONG_SIZE <= input.len() {
            replace(&mut self.long, long_hash(input, position), position);
            replace(&mut self.short, short_hash(input, position), position);
        }
    }
}

const LONG_SIZE: usize = 8;
const MIN_SIZE: usize = 4;

fn long_hash(input: &[u8], position: usize) -> usize {
    let bytes = *input[position..].first_chunk().expect("eight bytes");
    let hash = u64::from_le_bytes(bytes).wrapping_mul(0xCF1B_BCDC_B7A5_6463);
    (hash >> (u64::BITS - HASH_LOG)) as usize
}

fn short_hash(input: &[u8], position: usize) -> usize {
    let bytes = *input[position..].first_chunk().expect("eight bytes");
    let hash = (u64::from_le_bytes(bytes) << 24).wrapping_mul(889_523_592_379);
    (hash >> (u64::BITS - HASH_LOG)) as usize
}

/// Remembers a position, and returns the last one with the same hash.
fn replace(positions: &mut Positions, hash: usize, position: usize) -> Option<usize> {
    let last = core::mem::replace(&mut positions[hash], position as u32 + 1);
    (last as usize).checked_sub(1)
}

fn is_match<const SIZE: usize>(input: &[u8], candidate: usize, position: usize) -> bool {
    let bytes = |position: usize| input[position..].first_chunk::<SIZE>();
    // The search can go back a little at the start of a block, and find what it saw there.
    candidate < position
        && position - candidate <= WINDOW_SIZE
        && bytes(position).is_some_and(|expected| bytes(candidate) == Some(expected))
}

/// Returns the size of the match with this offset, if there is one.
fn match_size(input: &[u8], position: usize, offset: usize) -> Option<usize> {
    let candidate = position.checked_sub(offset)?;
    is_match::<MIN_SIZE>(input, candidate, position)
        .then(|| common_size(&input[candidate..], &input[position..]))
}

fn new_sequence(
    literals: usize,
    offset: usize,
    size: usize,
    repeated: &mut [usize; 3],
) -> Sequence {
    let short = match literals {
        0 => [repeated[1], repeated[2], repeated[0] - 1],
        _ => *repeated,
    };
    let value = match short.iter().position(|repeated| *repeated == offset) {
        Some(index) => index + 1,
        None => offset + 3,
    };
    resolve_offset(value, literals, repeated);
    Sequence {
        literals: literals as u32,
        offset_value: value as u32,
        size: size as u32,
    }
}
