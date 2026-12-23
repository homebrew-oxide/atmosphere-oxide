// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::marker::PhantomData;

use super::Digest;
use crate::bytes::ByteArray;

const LANES: usize = 25;
const STATE_SIZE: usize = LANES * 8;

/// Generates the round constants with the shift register of the standard.
const ROUND_CONSTANTS: [u64; 24] = {
    let mut constants = [0; 24];
    let mut register = 1u8;
    let mut round = 0;
    while round < 24 {
        let mut j = 0;
        while j < 7 {
            if register & 1 != 0 {
                constants[round] ^= 1 << ((1u32 << j) - 1);
            }
            register = (register << 1) ^ (0x71 * (register >> 7));
            j += 1;
        }
        round += 1;
    }
    constants
};

/// The output size of a SHA-3 function.
pub trait Sha3Size {
    type Output: ByteArray;
    /// The last byte of the object identifier.
    const IDENTIFIER: &'static [u8];
}

/// SHA-3 with the output size `S`.
#[derive(Debug)]
#[doc(alias = "Sha3Generator")]
pub struct Sha3<S> {
    state: [u64; LANES],
    buffered: usize,
    size: PhantomData<fn() -> S>,
}

/// The state of a [`Sha3`] at any point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct Sha3Context {
    pub hash_size: u32,
    pub buffered_bytes: u32,
    pub internal_state: [u64; LANES],
}

const _: () = assert!(size_of::<Sha3Context>() == 208);

macro_rules! sizes {
    ($($name:ident $marker:ident $bytes:literal $identifier:literal;)*) => {$(
        #[doc = concat!("A hash size of ", $bytes, " bytes.")]
        #[derive(Clone, Copy, Debug)]
        pub enum $marker {}

        impl Sha3Size for $marker {
            type Output = [u8; $bytes];
            const IDENTIFIER: &'static [u8] = &[
                0x30, 0x11 + $bytes, 0x30, 0x0D, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65,
                0x03, 0x04, 0x02, $identifier, 0x05, 0x00, 0x04, $bytes,
            ];
        }

        #[doc(alias = "Sha3Generator")]
        pub type $name = Sha3<$marker>;
    )*};
}

sizes! {
    Sha3_224 Size224 28 0x07;
    Sha3_256 Size256 32 0x08;
    Sha3_384 Size384 48 0x09;
    Sha3_512 Size512 64 0x0A;
}

impl<S> Clone for Sha3<S> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<S> Copy for Sha3<S> {}

impl<S: Sha3Size> Sha3<S> {
    /// Continues from a saved state. Returns `None` for another output size or
    /// if the state is not valid.
    #[doc(alias = "InitializeWithContext")]
    pub fn from_context(context: &Sha3Context) -> Option<Self> {
        let buffered = context.buffered_bytes as usize;
        let matches = context.hash_size as usize == Self::HASH_SIZE;
        (matches && buffered < Self::BLOCK_SIZE).then_some(Self {
            state: context.internal_state,
            buffered,
            size: PhantomData,
        })
    }

    #[doc(alias = "GetContext")]
    pub const fn context(&self) -> Sha3Context {
        Sha3Context {
            hash_size: Self::HASH_SIZE as u32,
            buffered_bytes: self.buffered as u32,
            internal_state: self.state,
        }
    }

    fn absorb(&mut self, index: usize, byte: u8) {
        self.state[index / 8] ^= u64::from(byte) << (index % 8 * 8);
    }
}

impl<S: Sha3Size> Digest for Sha3<S> {
    const BLOCK_SIZE: usize = STATE_SIZE - 2 * S::Output::LEN;
    const ASN1_IDENTIFIER: &'static [u8] = S::IDENTIFIER;

    type Output = S::Output;

    fn new() -> Self {
        Self {
            state: [0; LANES],
            buffered: 0,
            size: PhantomData,
        }
    }

    fn update(&mut self, data: &[u8]) {
        for &byte in data {
            self.absorb(self.buffered, byte);
            self.buffered += 1;
            if self.buffered == Self::BLOCK_SIZE {
                permute(&mut self.state);
                self.buffered = 0;
            }
        }
    }

    fn finish(mut self) -> S::Output {
        self.absorb(self.buffered, 0x06);
        self.absorb(Self::BLOCK_SIZE - 1, 0x80);
        permute(&mut self.state);
        let mut hash = S::Output::ZERO;
        let bytes = self.state.iter().flat_map(|lane| lane.to_le_bytes());
        for (target, byte) in hash.as_mut().iter_mut().zip(bytes) {
            *target = byte;
        }
        hash
    }
}

fn permute(state: &mut [u64; LANES]) {
    for constant in ROUND_CONSTANTS {
        let parity: [u64; 5] =
            core::array::from_fn(|x| (0..5).fold(0, |p, y| p ^ state[x + 5 * y]));
        for (i, lane) in state.iter_mut().enumerate() {
            *lane ^= parity[(i + 4) % 5] ^ parity[(i + 1) % 5].rotate_left(1);
        }

        // Each lane moves to the place of the next one and rotates.
        let (mut x, mut y, mut moved) = (1, 0, state[1]);
        for step in 0..24 {
            (x, y) = (y, (2 * x + 3 * y) % 5);
            let rotated = moved.rotate_left((step + 1) * (step + 2) / 2 % 64);
            moved = core::mem::replace(&mut state[x + 5 * y], rotated);
        }

        for row in state.as_chunks_mut::<5>().0 {
            let old = *row;
            for (x, lane) in row.iter_mut().enumerate() {
                *lane = old[x] ^ (!old[(x + 1) % 5] & old[(x + 2) % 5]);
            }
        }
        state[0] ^= constant;
    }
}
