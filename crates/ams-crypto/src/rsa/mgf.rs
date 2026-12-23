// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use crate::hash::Digest;

/// Combines `data` with the MGF1 mask that belongs to `seed`.
#[doc(alias = "ApplyMGF1")]
#[doc(alias = "DecodeMgf1")]
pub fn mgf1_xor<H: Digest>(data: &mut [u8], seed: &[u8]) {
    for (i, chunk) in data.chunks_mut(H::HASH_SIZE).enumerate() {
        let mut hash = H::new();
        hash.update(seed);
        hash.update(&(i as u32).to_be_bytes());
        crate::bytes::xor(chunk, hash.finish().as_ref());
    }
}
