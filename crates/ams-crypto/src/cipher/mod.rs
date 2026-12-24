// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

pub(crate) mod aes;
pub(crate) mod cbc;
pub(crate) mod ccm;
pub(crate) mod ctr;
pub(crate) mod gcm;
pub(crate) mod xts;

use crate::bytes::ByteArray;

/// The size of an AES block in bytes.
pub const BLOCK_SIZE: usize = 16;

pub type Block = [u8; BLOCK_SIZE];

/// How many blocks the modes hand to a cipher at once.
pub(crate) const BATCH: usize = 8;

/// A cipher with a fixed key that works on 16-byte blocks.
///
/// Implementations override the methods for several blocks if they can process
/// blocks in parallel.
pub trait BlockCipher {
    fn encrypt_block(&self, block: &mut Block);

    fn decrypt_block(&self, block: &mut Block);

    fn encrypt_blocks(&self, blocks: &mut [Block]) {
        blocks
            .iter_mut()
            .for_each(|block| self.encrypt_block(block));
    }

    fn decrypt_blocks(&self, blocks: &mut [Block]) {
        blocks
            .iter_mut()
            .for_each(|block| self.decrypt_block(block));
    }
}

impl<C: BlockCipher + ?Sized> BlockCipher for &C {
    fn encrypt_block(&self, block: &mut Block) {
        (**self).encrypt_block(block);
    }

    fn decrypt_block(&self, block: &mut Block) {
        (**self).decrypt_block(block);
    }

    fn encrypt_blocks(&self, blocks: &mut [Block]) {
        (**self).encrypt_blocks(blocks);
    }

    fn decrypt_blocks(&self, blocks: &mut [Block]) {
        (**self).decrypt_blocks(blocks);
    }
}

/// A cipher that is created from the bytes of its key.
pub trait KeyInit: BlockCipher + Sized {
    type Key: ByteArray;

    fn new(key: &Self::Key) -> Self;

    /// Changes the key without a second cipher on the stack.
    fn set_key(&mut self, key: &Self::Key);
}

/// Collects input until a block is full.
#[derive(Clone, Debug)]
pub(crate) struct Partial {
    block: Block,
    len: usize,
}

impl Partial {
    pub const fn new() -> Self {
        Self {
            block: [0; BLOCK_SIZE],
            len: 0,
        }
    }

    pub fn filled(&self) -> &[u8] {
        &self.block[..self.len]
    }

    /// Takes bytes from the front of `input`. Returns a block once it is full.
    pub fn fill(&mut self, input: &mut &[u8]) -> Option<Block> {
        let count = input.len().min(BLOCK_SIZE - self.len);
        let (head, rest) = input.split_at(count);
        self.block[self.len..self.len + count].copy_from_slice(head);
        self.len += count;
        *input = rest;
        (self.len == BLOCK_SIZE).then(|| {
            self.len = 0;
            self.block
        })
    }
}
