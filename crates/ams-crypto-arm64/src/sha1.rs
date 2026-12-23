// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::arch::aarch64::{
    uint32x4_t, vaddq_u32, vdupq_n_u32, vgetq_lane_u32, vreinterpretq_p128_u32,
    vreinterpretq_u8_p128, vreinterpretq_u32_p128, vreinterpretq_u32_u8, vrev32q_u8, vsha1cq_u32,
    vsha1h_u32, vsha1mq_u32, vsha1pq_u32, vsha1su0q_u32, vsha1su1q_u32,
};

use ams_crypto::Sha1Engine;

use crate::Armv8;

const ROUND_CONSTANTS: [u32; 4] = [0x5A827999, 0x6ED9EBA1, 0x8F1BBCDC, 0xCA62C1D6];

impl Sha1Engine for Armv8 {
    fn compress(state: &mut [u32; 5], blocks: &[[u8; 64]]) {
        // SAFETY: The crate only exists if the target has the features.
        unsafe { compress(state, blocks) }
    }
}

#[target_feature(enable = "neon,aes,sha2")]
fn compress(state: &mut [u32; 5], blocks: &[[u8; 64]]) {
    let [a, b, c, d, mut e] = *state;
    let packed = [a, b, c, d]
        .into_iter()
        .rev()
        .fold(0, |acc, word| acc << 32 | u128::from(word));
    let mut abcd = vreinterpretq_u32_p128(packed);

    for block in blocks {
        let (saved_abcd, saved_e) = (abcd, e);
        let words = block.as_chunks::<16>().0;
        let mut schedule: [uint32x4_t; 4] = core::array::from_fn(|i| {
            let bytes = vreinterpretq_u8_p128(u128::from_le_bytes(words[i]));
            vreinterpretq_u32_u8(vrev32q_u8(bytes))
        });

        for step in 0..20 {
            let sum = vaddq_u32(schedule[0], vdupq_n_u32(ROUND_CONSTANTS[step / 5]));
            let next_e = vsha1h_u32(vgetq_lane_u32::<0>(abcd));
            abcd = match step / 5 {
                0 => vsha1cq_u32(abcd, e, sum),
                2 => vsha1mq_u32(abcd, e, sum),
                _ => vsha1pq_u32(abcd, e, sum),
            };
            e = next_e;

            let [w0, w1, w2, w3] = schedule;
            schedule = [w1, w2, w3, vsha1su1q_u32(vsha1su0q_u32(w0, w1, w2), w3)];
        }

        abcd = vaddq_u32(abcd, saved_abcd);
        e = e.wrapping_add(saved_e);
    }

    let packed = vreinterpretq_p128_u32(abcd);
    *state = [
        packed as u32,
        (packed >> 32) as u32,
        (packed >> 64) as u32,
        (packed >> 96) as u32,
        e,
    ];
}
