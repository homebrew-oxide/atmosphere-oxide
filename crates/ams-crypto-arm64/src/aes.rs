// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::arch::aarch64::{
    uint8x16_t, vaesdq_u8, vaeseq_u8, vaesimcq_u8, vaesmcq_u8, vdupq_n_u32, veorq_u8,
    vgetq_lane_u32, vreinterpretq_p128_u8, vreinterpretq_u8_p128, vreinterpretq_u8_u32,
    vreinterpretq_u32_u8,
};
use core::fmt;

use ams_crypto::{BLOCK_SIZE, Block, BlockCipher, KeyInit, clear};

pub type Aes128 = Aes<16, 11>;
pub type Aes192 = Aes<24, 13>;
pub type Aes256 = Aes<32, 15>;

/// How many blocks go through the pipeline at once.
const LANES: usize = 8;

/// AES with ARMv8 instructions. `ROUND_KEYS` is the number of rounds plus one.
#[derive(Clone)]
#[doc(alias = "AesImpl")]
pub struct Aes<const KEY: usize, const ROUND_KEYS: usize> {
    encryption_keys: [Block; ROUND_KEYS],
    decryption_keys: [Block; ROUND_KEYS],
}

#[target_feature(enable = "neon,aes")]
fn load(block: &Block) -> uint8x16_t {
    vreinterpretq_u8_p128(u128::from_le_bytes(*block))
}

#[target_feature(enable = "neon,aes")]
fn store(vector: uint8x16_t) -> Block {
    vreinterpretq_p128_u8(vector).to_le_bytes()
}

/// Applies the S-box to each byte of a word.
#[target_feature(enable = "neon,aes")]
fn substitute(word: u32) -> u32 {
    let words = vreinterpretq_u8_u32(vdupq_n_u32(word));
    // All columns are the same, so the row shift changes nothing.
    vgetq_lane_u32::<0>(vreinterpretq_u32_u8(vaeseq_u8(
        words,
        load(&[0; BLOCK_SIZE]),
    )))
}

#[target_feature(enable = "neon,aes")]
fn decryption_key(key: &Block) -> Block {
    store(vaesimcq_u8(load(key)))
}

#[target_feature(enable = "neon,aes")]
fn encrypt<const N: usize, const ROUND_KEYS: usize>(
    blocks: &mut [Block; N],
    keys: &[Block; ROUND_KEYS],
) {
    let mut states: [uint8x16_t; N] = core::array::from_fn(|i| load(&blocks[i]));
    let Some((keys, [last, whitening])) = keys.split_last_chunk() else {
        return;
    };
    for key in keys {
        let key = load(key);
        for state in &mut states {
            *state = vaesmcq_u8(vaeseq_u8(*state, key));
        }
    }
    let (last, whitening) = (load(last), load(whitening));
    for (block, state) in blocks.iter_mut().zip(states) {
        *block = store(veorq_u8(vaeseq_u8(state, last), whitening));
    }
}

#[target_feature(enable = "neon,aes")]
fn decrypt<const N: usize, const ROUND_KEYS: usize>(
    blocks: &mut [Block; N],
    keys: &[Block; ROUND_KEYS],
) {
    let mut states: [uint8x16_t; N] = core::array::from_fn(|i| load(&blocks[i]));
    let Some((keys, [last, whitening])) = keys.split_last_chunk() else {
        return;
    };
    for key in keys {
        let key = load(key);
        for state in &mut states {
            *state = vaesimcq_u8(vaesdq_u8(*state, key));
        }
    }
    let (last, whitening) = (load(last), load(whitening));
    for (block, state) in blocks.iter_mut().zip(states) {
        *block = store(veorq_u8(vaesdq_u8(state, last), whitening));
    }
}

impl<const KEY: usize, const ROUND_KEYS: usize> Aes<KEY, ROUND_KEYS> {
    pub fn new(key: &[u8; KEY]) -> Self {
        let mut aes = Self {
            encryption_keys: [[0; BLOCK_SIZE]; ROUND_KEYS],
            decryption_keys: [[0; BLOCK_SIZE]; ROUND_KEYS],
        };
        aes.set_key(key);
        aes
    }

    /// Changes the key without a second cipher on the stack.
    pub fn set_key(&mut self, key: &[u8; KEY]) {
        const {
            assert!(matches!(KEY, 16 | 24 | 32) && ROUND_KEYS == KEY / 4 + 7);
        }
        let key_words = KEY / 4;
        let bytes = self.encryption_keys.as_flattened_mut();
        bytes[..KEY].copy_from_slice(key);

        let words = bytes.as_chunks_mut::<4>().0;
        let mut round_constant = 1u32;
        for i in key_words..words.len() {
            let mut word = u32::from_le_bytes(words[i - 1]);
            // SAFETY: The crate only exists if the target has the features.
            let substituted = unsafe { substitute(word) };
            if i % key_words == 0 {
                word = substituted.rotate_right(8) ^ round_constant;
                round_constant = (round_constant << 1) ^ (0x11B * (round_constant >> 7));
            } else if key_words > 6 && i % key_words == 4 {
                word = substituted;
            }
            word ^= u32::from_le_bytes(words[i - key_words]);
            words[i] = word.to_le_bytes();
        }

        self.decryption_keys = self.encryption_keys;
        self.decryption_keys.reverse();
        for key in &mut self.decryption_keys[1..ROUND_KEYS - 1] {
            // SAFETY: The crate only exists if the target has the features.
            *key = unsafe { decryption_key(key) };
        }
    }

    /// Returns the expanded key in the order of encryption.
    #[doc(alias = "GetRoundKey")]
    pub const fn round_keys(&self) -> &[Block; ROUND_KEYS] {
        &self.encryption_keys
    }
}

impl<const KEY: usize, const ROUND_KEYS: usize> KeyInit for Aes<KEY, ROUND_KEYS> {
    type Key = [u8; KEY];

    fn new(key: &[u8; KEY]) -> Self {
        Self::new(key)
    }

    fn set_key(&mut self, key: &[u8; KEY]) {
        self.set_key(key);
    }
}

impl<const KEY: usize, const ROUND_KEYS: usize> BlockCipher for Aes<KEY, ROUND_KEYS> {
    fn encrypt_block(&self, block: &mut Block) {
        self.encrypt_blocks(core::slice::from_mut(block));
    }

    fn decrypt_block(&self, block: &mut Block) {
        self.decrypt_blocks(core::slice::from_mut(block));
    }

    fn encrypt_blocks(&self, blocks: &mut [Block]) {
        let (lanes, rest) = blocks.as_chunks_mut::<LANES>();
        for lane in lanes {
            // SAFETY: The crate only exists if the target has the features.
            unsafe { encrypt(lane, &self.encryption_keys) };
        }
        for block in rest.as_chunks_mut::<1>().0 {
            // SAFETY: The crate only exists if the target has the features.
            unsafe { encrypt(block, &self.encryption_keys) };
        }
    }

    fn decrypt_blocks(&self, blocks: &mut [Block]) {
        let (lanes, rest) = blocks.as_chunks_mut::<LANES>();
        for lane in lanes {
            // SAFETY: The crate only exists if the target has the features.
            unsafe { decrypt(lane, &self.decryption_keys) };
        }
        for block in rest.as_chunks_mut::<1>().0 {
            // SAFETY: The crate only exists if the target has the features.
            unsafe { decrypt(block, &self.decryption_keys) };
        }
    }
}

impl<const KEY: usize, const ROUND_KEYS: usize> Drop for Aes<KEY, ROUND_KEYS> {
    fn drop(&mut self) {
        clear(self.encryption_keys.as_flattened_mut());
        clear(self.decryption_keys.as_flattened_mut());
    }
}

impl<const KEY: usize, const ROUND_KEYS: usize> fmt::Debug for Aes<KEY, ROUND_KEYS> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Aes").finish_non_exhaustive()
    }
}
