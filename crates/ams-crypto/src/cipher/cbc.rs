// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use super::{BATCH, BLOCK_SIZE, Block, BlockCipher, Partial};
use crate::bytes::xor;

/// Encrypts a stream in CBC mode, without padding.
#[derive(Clone, Debug)]
pub struct CbcEncryptor<C> {
    cipher: C,
    iv: Block,
    partial: Partial,
}

/// Decrypts a stream in CBC mode, without padding.
#[derive(Clone, Debug)]
pub struct CbcDecryptor<C> {
    cipher: C,
    iv: Block,
    partial: Partial,
}

macro_rules! cbc {
    ($name:ident, $blocks:ident) => {
        impl<C: BlockCipher> $name<C> {
            pub const fn new(cipher: C, iv: &Block) -> Self {
                Self {
                    cipher,
                    iv: *iv,
                    partial: Partial::new(),
                }
            }

            /// Returns the number of input bytes that wait for a full block.
            #[doc(alias = "GetBufferedDataSize")]
            pub fn buffered(&self) -> usize {
                self.partial.filled().len()
            }

            /// Processes input and returns how many bytes of `output` it wrote.
            ///
            /// Only full blocks are written. The rest waits for more input.
            pub fn update(&mut self, output: &mut [u8], mut input: &[u8]) -> usize {
                let mut written = 0;
                if self.buffered() > 0 {
                    let Some(mut block) = self.partial.fill(&mut input) else {
                        return 0;
                    };
                    self.$blocks(core::slice::from_mut(&mut block));
                    output[..BLOCK_SIZE].copy_from_slice(&block);
                    written = BLOCK_SIZE;
                }
                let full = input.len() / BLOCK_SIZE * BLOCK_SIZE;
                let (full, mut rest) = input.split_at(full);
                let output = &mut output[written..written + full.len()];
                output.copy_from_slice(full);
                self.$blocks(output.as_chunks_mut().0);
                self.partial.fill(&mut rest);
                written + full.len()
            }
        }
    };
}

cbc!(CbcEncryptor, encrypt_blocks);
cbc!(CbcDecryptor, decrypt_blocks);

impl<C: BlockCipher> CbcEncryptor<C> {
    /// Encrypts whole blocks in place.
    pub fn encrypt_blocks(&mut self, blocks: &mut [Block]) {
        for block in blocks {
            xor(block, &self.iv);
            self.cipher.encrypt_block(block);
            self.iv = *block;
        }
    }
}

impl<C: BlockCipher> CbcDecryptor<C> {
    /// Decrypts whole blocks in place.
    pub fn decrypt_blocks(&mut self, blocks: &mut [Block]) {
        for blocks in blocks.chunks_mut(BATCH) {
            let mut ciphertext = [[0; BLOCK_SIZE]; BATCH];
            let ciphertext = &mut ciphertext[..blocks.len()];
            ciphertext.copy_from_slice(blocks);
            self.cipher.decrypt_blocks(blocks);
            for (block, ciphertext) in blocks.iter_mut().zip(ciphertext) {
                xor(block, &self.iv);
                self.iv = *ciphertext;
            }
        }
    }
}
