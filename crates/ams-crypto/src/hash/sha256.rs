// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::marker::PhantomData;

use super::{Buffer, Digest, Software};

const INITIAL_STATE: [u32; 8] = [
    0x6A09E667, 0xBB67AE85, 0x3C6EF372, 0xA54FF53A, 0x510E527F, 0x9B05688C, 0x1F83D9AB, 0x5BE0CD19,
];

#[rustfmt::skip]
const ROUND_CONSTANTS: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

/// The compression function of SHA-256.
pub trait Sha256Engine {
    fn compress(state: &mut [u32; 8], blocks: &[[u8; 64]]);
}

/// The state of a [`Sha256`] between two blocks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct Sha256Context {
    pub intermediate_hash: [u32; 8],
    pub bits_consumed: u64,
}

const _: () = assert!(size_of::<Sha256Context>() == 40);

/// SHA-256.
#[derive(Debug)]
#[doc(alias = "Sha256Generator")]
pub struct Sha256<E = Software> {
    state: [u32; 8],
    // The size of the blocks that are done.
    bits_consumed: u64,
    buffer: Buffer,
    engine: PhantomData<fn() -> E>,
}

impl<E> Clone for Sha256<E> {
    fn clone(&self) -> Self {
        Self {
            buffer: self.buffer.clone(),
            ..*self
        }
    }
}

impl<E> Sha256<E> {
    /// Continues a hash from a state that was saved between two blocks.
    #[doc(alias = "InitializeWithContext")]
    pub const fn from_context(context: &Sha256Context) -> Self {
        Self {
            state: context.intermediate_hash,
            bits_consumed: context.bits_consumed,
            buffer: Buffer::new(),
            engine: PhantomData,
        }
    }

    /// Returns the state after the last full block.
    #[doc(alias = "GetContext")]
    pub const fn context(&self) -> Sha256Context {
        Sha256Context {
            intermediate_hash: self.state,
            bits_consumed: self.bits_consumed,
        }
    }

    /// Returns the size of the input that is not part of the context yet.
    #[doc(alias = "GetBufferedDataSize")]
    pub const fn buffered(&self) -> usize {
        self.buffer.len()
    }

    /// Returns the input that is not part of the context yet.
    #[doc(alias = "GetBufferedData")]
    pub fn buffered_data(&self) -> &[u8] {
        self.buffer.data()
    }
}

const fn compress_block(state: &mut [u32; 8], block: &[u8; 64]) {
    let mut schedule = [0; 64];
    let mut i = 0;
    while i < 64 {
        schedule[i] = if i < 16 {
            u32::from_be_bytes(block.as_chunks().0[i])
        } else {
            let (x, y) = (schedule[i - 15], schedule[i - 2]);
            let s0 = u32::rotate_right(x, 7) ^ u32::rotate_right(x, 18) ^ (x >> 3);
            let s1 = u32::rotate_right(y, 17) ^ u32::rotate_right(y, 19) ^ (y >> 10);
            u32::wrapping_add(schedule[i - 16], s0)
                .wrapping_add(schedule[i - 7])
                .wrapping_add(s1)
        };
        i += 1;
    }

    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
    let mut i = 0;
    while i < 64 {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let t1 = h
            .wrapping_add(s1)
            .wrapping_add((e & f) ^ (!e & g))
            .wrapping_add(ROUND_CONSTANTS[i])
            .wrapping_add(schedule[i]);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let t2 = s0.wrapping_add((a & b) ^ (a & c) ^ (b & c));
        (h, g, f, e) = (g, f, e, d.wrapping_add(t1));
        (d, c, b, a) = (c, b, a, t1.wrapping_add(t2));
        i += 1;
    }

    let work = [a, b, c, d, e, f, g, h];
    let mut i = 0;
    while i < 8 {
        state[i] = state[i].wrapping_add(work[i]);
        i += 1;
    }
}

const fn to_bytes(state: &[u32; 8]) -> [u8; 32] {
    let mut hash = [0; 32];
    let mut i = 0;
    while i < 8 {
        hash.as_chunks_mut().0[i] = state[i].to_be_bytes();
        i += 1;
    }
    hash
}

/// Returns the SHA-256 of a message, also in constants.
pub const fn sha256(data: &[u8]) -> [u8; 32] {
    let mut state = INITIAL_STATE;
    let (blocks, rest) = data.as_chunks();
    let mut i = 0;
    while i < blocks.len() {
        compress_block(&mut state, &blocks[i]);
        i += 1;
    }

    let mut last = [0; 128];
    last.split_at_mut(rest.len()).0.copy_from_slice(rest);
    last[rest.len()] = 0x80;
    let end = if rest.len() < 56 { 64 } else { 128 };
    let length = (data.len() as u64 * 8).to_be_bytes();
    last.split_at_mut(end - 8)
        .1
        .split_at_mut(8)
        .0
        .copy_from_slice(&length);
    let blocks = last.as_chunks().0;
    compress_block(&mut state, &blocks[0]);
    if end == 128 {
        compress_block(&mut state, &blocks[1]);
    }
    to_bytes(&state)
}

impl Sha256Engine for Software {
    fn compress(state: &mut [u32; 8], blocks: &[[u8; 64]]) {
        blocks.iter().for_each(|block| compress_block(state, block));
    }
}

impl<E: Sha256Engine> Digest for Sha256<E> {
    const BLOCK_SIZE: usize = 64;
    const ASN1_IDENTIFIER: &'static [u8] = &[
        0x30, 0x31, 0x30, 0x0D, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01,
        0x05, 0x00, 0x04, 0x20,
    ];

    type Output = [u8; 32];

    fn new() -> Self {
        Self::from_context(&Sha256Context {
            intermediate_hash: INITIAL_STATE,
            bits_consumed: 0,
        })
    }

    fn update(&mut self, data: &[u8]) {
        self.buffer.update(data, |blocks| {
            self.bits_consumed += size_of_val(blocks) as u64 * 8;
            E::compress(&mut self.state, blocks);
        });
    }

    #[doc(alias = "GenerateSha256")]
    fn finish(mut self) -> [u8; 32] {
        let length = (self.bits_consumed + self.buffer.len() as u64 * 8).to_be_bytes();
        self.buffer
            .finish(length, |blocks| E::compress(&mut self.state, blocks));
        to_bytes(&self.state)
    }
}
