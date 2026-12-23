// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use super::{BATCH, BLOCK_SIZE, Block, BlockCipher};
use crate::bytes::{clear, xor};

/// Encrypts or decrypts a stream in CTR mode with a 128-bit big endian counter.
#[derive(Clone, Debug)]
#[doc(alias = "CtrEncryptor")]
#[doc(alias = "CtrDecryptor")]
pub struct Ctr<C> {
    cipher: C,
    counter: Block,
    key_stream: Block,
    // How much of `key_stream` is used up. Zero means that there is none left.
    used: usize,
}

impl<C: BlockCipher> Ctr<C> {
    pub const fn new(cipher: C, iv: &Block) -> Self {
        Self {
            cipher,
            counter: *iv,
            key_stream: [0; BLOCK_SIZE],
            used: 0,
        }
    }

    /// Starts `offset` bytes into the stream that belongs to `iv`.
    #[doc(alias = "InitializeWithOffset")]
    pub fn with_offset(cipher: C, iv: &Block, offset: u64) -> Self {
        let mut ctr = Self::new(cipher, iv);
        ctr.advance(offset / BLOCK_SIZE as u64);
        ctr.used = (offset % BLOCK_SIZE as u64) as usize;
        if ctr.used > 0 {
            ctr.key_stream = ctr.counter;
            ctr.cipher.encrypt_block(&mut ctr.key_stream);
            ctr.advance(1);
        }
        ctr
    }

    /// Starts over with another initial counter and the same key.
    #[doc(alias = "SwitchMessage")]
    pub const fn reset(&mut self, iv: &Block) {
        self.counter = *iv;
        self.used = 0;
    }

    /// Skips blocks of the key stream.
    #[doc(alias = "IncrementCounter")]
    pub const fn advance(&mut self, blocks: u64) {
        let counter = u128::from_be_bytes(self.counter);
        self.counter = counter.wrapping_add(blocks as u128).to_be_bytes();
    }

    /// Encrypts or decrypts in place.
    pub fn apply(&mut self, data: &mut [u8]) {
        let mut data = data;
        if self.used > 0 {
            let count = data.len().min(BLOCK_SIZE - self.used);
            let (head, rest) = data.split_at_mut(count);
            xor(head, &self.key_stream[self.used..]);
            self.used = (self.used + count) % BLOCK_SIZE;
            data = rest;
        }

        for chunk in data.chunks_mut(BATCH * BLOCK_SIZE) {
            let mut blocks = [[0; BLOCK_SIZE]; BATCH];
            let blocks = &mut blocks[..chunk.len().div_ceil(BLOCK_SIZE)];
            for block in &mut *blocks {
                *block = self.counter;
                self.advance(1);
            }
            self.cipher.encrypt_blocks(blocks);
            xor(chunk, blocks.as_flattened());
            if let Some(last) = blocks.last() {
                self.key_stream = *last;
                self.used = chunk.len() % BLOCK_SIZE;
            }
        }
    }

    /// Encrypts or decrypts `input` into `output` of the same length.
    #[doc(alias = "Update")]
    pub fn update(&mut self, output: &mut [u8], input: &[u8]) {
        output.copy_from_slice(input);
        self.apply(output);
    }
}

impl<C> Drop for Ctr<C> {
    fn drop(&mut self) {
        clear(&mut self.key_stream);
    }
}
