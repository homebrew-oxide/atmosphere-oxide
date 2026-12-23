// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::marker::PhantomData;

use super::{Buffer, Digest, Software};

/// The compression function of SHA-1.
pub trait Sha1Engine {
    fn compress(state: &mut [u32; 5], blocks: &[[u8; 64]]);
}

/// SHA-1.
#[derive(Debug)]
#[doc(alias = "Sha1Generator")]
pub struct Sha1<E = Software> {
    state: [u32; 5],
    size: u64,
    buffer: Buffer,
    engine: PhantomData<fn() -> E>,
}

impl<E> Clone for Sha1<E> {
    fn clone(&self) -> Self {
        Self {
            buffer: self.buffer.clone(),
            ..*self
        }
    }
}

impl Sha1Engine for Software {
    fn compress(state: &mut [u32; 5], blocks: &[[u8; 64]]) {
        for block in blocks {
            let mut schedule = [0; 80];
            for (word, bytes) in schedule.iter_mut().zip(block.as_chunks().0) {
                *word = u32::from_be_bytes(*bytes);
            }
            for i in 16..80 {
                let word = schedule[i - 3] ^ schedule[i - 8] ^ schedule[i - 14] ^ schedule[i - 16];
                schedule[i] = u32::rotate_left(word, 1);
            }

            let [mut a, mut b, mut c, mut d, mut e] = *state;
            for (i, word) in schedule.into_iter().enumerate() {
                let (mix, constant) = match i / 20 {
                    0 => ((b & c) | (!b & d), 0x5A827999),
                    1 => (b ^ c ^ d, 0x6ED9EBA1),
                    2 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                    _ => (b ^ c ^ d, 0xCA62C1D6_u32),
                };
                let next = (a.rotate_left(5).wrapping_add(mix))
                    .wrapping_add(e)
                    .wrapping_add(constant)
                    .wrapping_add(word);
                (a, b, c, d, e) = (next, a, b.rotate_left(30), c, d);
            }
            for (state, value) in state.iter_mut().zip([a, b, c, d, e]) {
                *state = state.wrapping_add(value);
            }
        }
    }
}

impl<E: Sha1Engine> Digest for Sha1<E> {
    const BLOCK_SIZE: usize = 64;
    const ASN1_IDENTIFIER: &'static [u8] = &[
        0x30, 0x21, 0x30, 0x09, 0x06, 0x05, 0x2B, 0x0E, 0x03, 0x02, 0x1A, 0x05, 0x00, 0x04, 0x14,
    ];

    type Output = [u8; 20];

    fn new() -> Self {
        Self {
            state: [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0],
            size: 0,
            buffer: Buffer::new(),
            engine: PhantomData,
        }
    }

    fn update(&mut self, data: &[u8]) {
        self.size += data.len() as u64;
        self.buffer
            .update(data, |blocks| E::compress(&mut self.state, blocks));
    }

    #[doc(alias = "GenerateSha1")]
    fn finish(mut self) -> [u8; 20] {
        let length = (self.size * 8).to_be_bytes();
        self.buffer
            .finish(length, |blocks| E::compress(&mut self.state, blocks));
        let mut hash = [0; 20];
        for (bytes, word) in hash.as_chunks_mut().0.iter_mut().zip(self.state) {
            *bytes = word.to_be_bytes();
        }
        hash
    }
}
