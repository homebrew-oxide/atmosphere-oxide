// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::arch::aarch64::{
    uint32x4_t, vaddq_u32, vreinterpretq_p128_u32, vreinterpretq_u8_p128, vreinterpretq_u32_p128,
    vreinterpretq_u32_u8, vrev32q_u8, vsha256h2q_u32, vsha256hq_u32, vsha256su0q_u32,
    vsha256su1q_u32,
};

use ams_crypto::Sha256Engine;

use crate::Armv8;

#[rustfmt::skip]
const ROUND_CONSTANTS: [[u32; 4]; 16] = [
    [0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5], [0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5],
    [0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3], [0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174],
    [0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc], [0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da],
    [0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7], [0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967],
    [0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13], [0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85],
    [0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3], [0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070],
    [0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5], [0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3],
    [0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208], [0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2],
];

impl Sha256Engine for Armv8 {
    fn compress(state: &mut [u32; 8], blocks: &[[u8; 64]]) {
        // SAFETY: The crate only exists if the target has the features.
        unsafe { compress(state, blocks) }
    }
}

#[target_feature(enable = "neon,aes")]
fn load(words: &[u32]) -> uint32x4_t {
    let packed = words
        .iter()
        .rev()
        .fold(0, |acc, &word| acc << 32 | u128::from(word));
    vreinterpretq_u32_p128(packed)
}

#[target_feature(enable = "neon,aes")]
fn store(words: &mut [u32], vector: uint32x4_t) {
    let packed = vreinterpretq_p128_u32(vector);
    for (i, word) in words.iter_mut().enumerate() {
        *word = (packed >> (32 * i)) as u32;
    }
}

#[target_feature(enable = "neon,aes,sha2")]
fn compress(state: &mut [u32; 8], blocks: &[[u8; 64]]) {
    let (low, high) = state.split_at_mut(4);
    let (mut abcd, mut efgh) = (load(low), load(high));

    for block in blocks {
        let saved = (abcd, efgh);
        let words = block.as_chunks::<16>().0;
        let mut schedule: [uint32x4_t; 4] = core::array::from_fn(|i| {
            let bytes = vreinterpretq_u8_p128(u128::from_le_bytes(words[i]));
            vreinterpretq_u32_u8(vrev32q_u8(bytes))
        });

        for constants in &ROUND_CONSTANTS {
            let sum = vaddq_u32(schedule[0], load(constants));
            (abcd, efgh) = (
                vsha256hq_u32(abcd, efgh, sum),
                vsha256h2q_u32(efgh, abcd, sum),
            );

            let [w0, w1, w2, w3] = schedule;
            schedule = [w1, w2, w3, vsha256su1q_u32(vsha256su0q_u32(w0, w1), w2, w3)];
        }

        abcd = vaddq_u32(abcd, saved.0);
        efgh = vaddq_u32(efgh, saved.1);
    }

    store(low, abcd);
    store(high, efgh);
}
