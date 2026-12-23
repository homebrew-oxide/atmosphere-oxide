// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The hash of the checksum in Zstandard frames.

const PRIMES: [u64; 5] = [
    0x9E37_79B1_85EB_CA87,
    0xC2B2_AE3D_27D4_EB4F,
    0x1656_67B1_9E37_79F9,
    0x85EB_CA77_C2B2_AE63,
    0x27D4_EB2F_1656_67C5,
];

fn round(state: u64, word: u64) -> u64 {
    let state = state.wrapping_add(word.wrapping_mul(PRIMES[1]));
    state.rotate_left(31).wrapping_mul(PRIMES[0])
}

/// Returns the XXH64 hash with the seed zero.
pub fn hash(data: &[u8]) -> u64 {
    let (blocks, mut rest) = data.as_chunks::<32>();
    let mut hash = PRIMES[4];
    if !blocks.is_empty() {
        let mut state = [
            PRIMES[0].wrapping_add(PRIMES[1]),
            PRIMES[1],
            0,
            PRIMES[0].wrapping_neg(),
        ];
        for block in blocks {
            for (state, bytes) in state.iter_mut().zip(block.as_chunks().0) {
                *state = round(*state, u64::from_le_bytes(*bytes));
            }
        }
        let rotated = state.iter().zip([1, 7, 12, 18]);
        hash = rotated.fold(0, |hash: u64, (state, count)| {
            hash.wrapping_add(state.rotate_left(count))
        });
        for state in state {
            hash = (hash ^ round(0, state)).wrapping_mul(PRIMES[0]);
            hash = hash.wrapping_add(PRIMES[3]);
        }
    }
    hash = hash.wrapping_add(data.len() as u64);
    while let Some((bytes, after)) = rest.split_first_chunk() {
        hash = (hash ^ round(0, u64::from_le_bytes(*bytes))).rotate_left(27);
        hash = hash.wrapping_mul(PRIMES[0]).wrapping_add(PRIMES[3]);
        rest = after;
    }
    if let Some((bytes, after)) = rest.split_first_chunk::<4>() {
        hash ^= u64::from(u32::from_le_bytes(*bytes)).wrapping_mul(PRIMES[0]);
        hash = hash.rotate_left(23).wrapping_mul(PRIMES[1]);
        hash = hash.wrapping_add(PRIMES[2]);
        rest = after;
    }
    for byte in rest {
        hash ^= u64::from(*byte).wrapping_mul(PRIMES[4]);
        hash = hash.rotate_left(11).wrapping_mul(PRIMES[0]);
    }
    hash = (hash ^ (hash >> 33)).wrapping_mul(PRIMES[1]);
    hash = (hash ^ (hash >> 29)).wrapping_mul(PRIMES[2]);
    hash ^ (hash >> 32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_known_hashes() {
        assert_eq!(hash(b""), 0xEF46_DB37_51D8_E999);
        assert_eq!(hash(b"abc"), 0x44BC_2CF5_AD77_0999);
        let text = b"Nobody inspects the spammish repetition";
        assert_eq!(hash(text), 0xFBCE_A83C_8A37_8BF1);
    }
}
