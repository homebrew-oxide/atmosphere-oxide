// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use super::{BLOCK_SIZE, Block, BlockCipher, KeyInit};
use crate::bytes::{clear, xor};

pub type Aes128 = Aes<16, 11>;
pub type Aes192 = Aes<24, 13>;
pub type Aes256 = Aes<32, 15>;

const fn times2(x: u8) -> u8 {
    (x << 1) ^ (0x1B * (x >> 7))
}

const SBOX: [u8; 256] = {
    let mut sbox = [0; 256];
    // `p` runs through all nonzero elements, `q` is always its inverse.
    let (mut p, mut q) = (1u8, 1u8);
    loop {
        p ^= times2(p);
        q ^= q << 1;
        q ^= q << 2;
        q ^= q << 4;
        q ^= 0x09 * (q >> 7);
        sbox[p as usize] =
            q ^ q.rotate_left(1) ^ q.rotate_left(2) ^ q.rotate_left(3) ^ q.rotate_left(4) ^ 0x63;
        if p == 1 {
            break;
        }
    }
    sbox[0] = 0x63;
    sbox
};

const INVERSE_SBOX: [u8; 256] = {
    let mut inverse = [0; 256];
    let mut i = 0;
    while i < 256 {
        inverse[SBOX[i] as usize] = i as u8;
        i += 1;
    }
    inverse
};

/// AES in software. `ROUND_KEYS` is the number of rounds plus one.
#[derive(Clone)]
#[doc(alias = "AesEncryptor128")]
#[doc(alias = "AesDecryptor128")]
pub struct Aes<const KEY: usize, const ROUND_KEYS: usize> {
    round_keys: [Block; ROUND_KEYS],
}

impl<const KEY: usize, const ROUND_KEYS: usize> Aes<KEY, ROUND_KEYS> {
    pub fn new(key: &[u8; KEY]) -> Self {
        let mut aes = Self {
            round_keys: [[0; BLOCK_SIZE]; ROUND_KEYS],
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
        let words = self.round_keys.as_flattened_mut().as_chunks_mut::<4>().0;
        let (head, _) = words.split_at_mut(key_words);
        head.as_flattened_mut().copy_from_slice(key);

        let mut round_constant = 1;
        for i in key_words..words.len() {
            let mut word = words[i - 1];
            if i % key_words == 0 {
                // `rotate_left` would need more stack than all the rest.
                let [a, b, c, d] = word;
                word = [b, c, d, a].map(|byte| SBOX[usize::from(byte)]);
                word[0] ^= round_constant;
                round_constant = times2(round_constant);
            } else if key_words > 6 && i % key_words == 4 {
                word = word.map(|byte| SBOX[usize::from(byte)]);
            }
            xor(&mut word, &words[i - key_words]);
            words[i] = word;
        }
    }

    /// Returns the expanded key in the order of encryption.
    #[doc(alias = "GetRoundKey")]
    pub const fn round_keys(&self) -> &[Block; ROUND_KEYS] {
        &self.round_keys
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
        xor(block, &self.round_keys[0]);
        for (i, key) in self.round_keys.iter().enumerate().skip(1) {
            // Combines the byte substitution and the row shift.
            let state = *block;
            for (i, byte) in block.iter_mut().enumerate() {
                *byte = SBOX[usize::from(state[(i * 5) % 16])];
            }
            if i != ROUND_KEYS - 1 {
                mix_columns(block);
            }
            xor(block, key);
        }
    }

    fn decrypt_block(&self, block: &mut Block) {
        for (i, key) in self.round_keys.iter().enumerate().skip(1).rev() {
            xor(block, key);
            if i != ROUND_KEYS - 1 {
                // Three times the forward matrix is the inverse matrix.
                mix_columns(block);
                mix_columns(block);
                mix_columns(block);
            }
            let state = *block;
            for (i, byte) in state.iter().enumerate() {
                block[(i * 5) % 16] = INVERSE_SBOX[usize::from(*byte)];
            }
        }
        xor(block, &self.round_keys[0]);
    }
}

fn mix_columns(block: &mut Block) {
    for column in block.as_chunks_mut::<4>().0 {
        let [a, b, c, d] = *column;
        let all = a ^ b ^ c ^ d;
        *column = [
            a ^ all ^ times2(a ^ b),
            b ^ all ^ times2(b ^ c),
            c ^ all ^ times2(c ^ d),
            d ^ all ^ times2(d ^ a),
        ];
    }
}

impl<const KEY: usize, const ROUND_KEYS: usize> Drop for Aes<KEY, ROUND_KEYS> {
    fn drop(&mut self) {
        clear(self.round_keys.as_flattened_mut());
    }
}

impl<const KEY: usize, const ROUND_KEYS: usize> core::fmt::Debug for Aes<KEY, ROUND_KEYS> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Aes").finish_non_exhaustive()
    }
}
