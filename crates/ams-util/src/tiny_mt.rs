// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

const MAT1: u32 = 0x8F70_11EE;
const MAT2: u32 = 0xFC78_FF1F;
const TMAT: u32 = 0x3793_FDFF;
const TOP_MASK: u32 = 0x7FFF_FFFF;
const MIN_INIT_ITERATIONS: usize = 8;
const DISCARDED_OUTPUTS: usize = 8;

/// The state of a [`TinyMt`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(transparent)]
pub struct TinyMtState(pub [u32; 4]);

/// The TinyMT pseudo random number generator. Not for cryptography.
#[derive(Clone, Debug)]
pub struct TinyMt {
    state: [u32; 4],
}

impl TinyMt {
    #[doc(alias = "Initialize")]
    pub fn from_seed(seed: u32) -> Self {
        let mut state = [seed, MAT1, MAT2, TMAT];
        for i in 1..MIN_INIT_ITERATIONS {
            let previous = state[(i - 1) % 4];
            let mixed = previous ^ (previous >> 30);
            state[i % 4] ^= mixed.wrapping_mul(0x6C07_8965).wrapping_add(i as u32);
        }
        Self::finish(state)
    }

    #[doc(alias = "Initialize")]
    pub fn from_seeds(seeds: &[u32]) -> Self {
        let mut state = [0, MAT1, MAT2, TMAT];
        let iterations = (seeds.len() + 1).max(MIN_INIT_ITERATIONS) - 1;

        mix_plus(&mut state, 0, seeds.len() as u32);
        for i in 0..iterations {
            mix_plus(&mut state, (i + 1) % 4, seeds.get(i).copied().unwrap_or(0));
        }
        for i in 0..4 {
            mix_xor(&mut state, (i + 1 + iterations) % 4);
        }
        Self::finish(state)
    }

    fn finish(mut state: [u32; 4]) -> Self {
        if state[0] & TOP_MASK == 0 && state[1..] == [0; 3] {
            state = b"TINY".map(u32::from);
        }
        let mut rng = Self { state };
        for _ in 0..DISCARDED_OUTPUTS {
            rng.next_u32();
        }
        rng
    }

    #[doc(alias = "SetState")]
    pub const fn from_state(state: TinyMtState) -> Self {
        Self { state: state.0 }
    }

    #[doc(alias = "GetState")]
    pub const fn state(&self) -> TinyMtState {
        TinyMtState(self.state)
    }

    #[doc(alias = "GenerateRandomU32")]
    pub fn next_u32(&mut self) -> u32 {
        let [s0, s1, s2, s3] = self.state;
        let x = (s0 & TOP_MASK) ^ s1 ^ s2;
        let x = x ^ (x << 1);
        let y = s3 ^ (s3 >> 1) ^ x;

        self.state = [s1, s2, x ^ (y << 10), y];
        if y & 1 != 0 {
            self.state[1] ^= MAT1;
            self.state[2] ^= MAT2;
        }

        let t1 = self.state[0].wrapping_add(self.state[2] >> 8);
        let t0 = self.state[3] ^ t1;
        if t1 & 1 != 0 { t0 ^ TMAT } else { t0 }
    }

    #[doc(alias = "GenerateRandomU64")]
    pub fn next_u64(&mut self) -> u64 {
        let low = self.next_u32();
        u64::from(self.next_u32()) << 32 | u64::from(low)
    }

    /// Returns a value in `0.0..1.0`.
    #[doc(alias = "GenerateRandomF32")]
    pub fn next_f32(&mut self) -> f32 {
        (self.next_u32() >> 8) as f32 * (1.0 / (1u32 << 24) as f32)
    }

    /// Returns a value in `0.0..1.0`.
    #[doc(alias = "GenerateRandomF64")]
    pub fn next_f64(&mut self) -> f64 {
        const SHIFT1: u32 = (64 - 53) / 2;
        const SHIFT2: u32 = (64 - 53) - SHIFT1;
        let first = f64::from(self.next_u32() >> SHIFT1);
        let second = f64::from(self.next_u32() >> SHIFT2);
        (first * (1u64 << (32 - SHIFT2)) as f64 + second) * (1.0 / (1u64 << 53) as f64)
    }

    /// Fills `bytes` with random data.
    ///
    /// Whole words go to addresses that are a multiple of four, so the output
    /// depends on the alignment of `bytes`, like upstream.
    #[doc(alias = "GenerateRandomBytes")]
    pub fn fill(&mut self, bytes: &mut [u8]) {
        let misalignment = bytes.as_ptr().addr() % 4;
        let head = if misalignment == 0 {
            0
        } else {
            4 - misalignment
        };
        let (head, body) = bytes.split_at_mut(head.min(bytes.len()));
        if !head.is_empty() {
            let word = self.next_u32().to_ne_bytes();
            head.copy_from_slice(&word[..head.len()]);
        }
        for chunk in body.chunks_mut(4) {
            let word = self.next_u32().to_ne_bytes();
            chunk.copy_from_slice(&word[..chunk.len()]);
        }
    }
}

fn mix_plus(state: &mut [u32; 4], index: usize, value: u32) {
    let [i0, i1, i2, i3] = [0, 1, 2, 3].map(|i| (index + i) % 4);
    let x = state[i0] ^ state[i1] ^ state[i3];
    let x = (x ^ (x >> 27)).wrapping_mul(0x0019_660D);
    let y = x.wrapping_add(index as u32).wrapping_add(value);
    state[i0] = y;
    state[i1] = state[i1].wrapping_add(x);
    state[i2] = state[i2].wrapping_add(y);
}

fn mix_xor(state: &mut [u32; 4], index: usize) {
    let [i0, i1, i2, i3] = [0, 1, 2, 3].map(|i| (index + i) % 4);
    let x = state[i0].wrapping_add(state[i1]).wrapping_add(state[i3]);
    let x = (x ^ (x >> 27)).wrapping_mul(0x5D58_8B65);
    let y = x.wrapping_sub(index as u32);
    state[i0] = y;
    state[i1] ^= x;
    state[i2] ^= y;
}
