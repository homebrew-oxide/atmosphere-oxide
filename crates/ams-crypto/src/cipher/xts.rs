// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use super::{BATCH, BLOCK_SIZE, Block, BlockCipher, Partial};
use crate::bytes::xor;

/// The part of XTS that both directions share.
///
/// The last full block always waits, because ciphertext stealing changes it if
/// a partial block follows.
#[derive(Clone, Debug)]
struct Xts<C> {
    cipher: C,
    tweak: Block,
    partial: Partial,
    last: Option<Block>,
}

type Crypt<C> = fn(&C, &mut [Block]);

const fn next_tweak(tweak: &Block) -> Block {
    let tweak = u128::from_le_bytes(*tweak);
    ((tweak << 1) ^ (0x87 * (tweak >> 127))).to_le_bytes()
}

impl<C: BlockCipher> Xts<C> {
    fn new(cipher: C, tweak_cipher: &impl BlockCipher, iv: &Block) -> Self {
        let mut tweak = *iv;
        tweak_cipher.encrypt_block(&mut tweak);
        Self {
            cipher,
            tweak,
            partial: Partial::new(),
            last: None,
        }
    }

    fn crypt_with(&self, block: &mut Block, tweak: &Block, crypt: Crypt<C>) {
        xor(block, tweak);
        crypt(&self.cipher, core::slice::from_mut(block));
        xor(block, tweak);
    }

    fn crypt_blocks(&mut self, blocks: &mut [Block], crypt: Crypt<C>) {
        for blocks in blocks.chunks_mut(BATCH) {
            let mut tweaks = [[0; BLOCK_SIZE]; BATCH];
            for (block, tweak) in blocks.iter_mut().zip(&mut tweaks) {
                *tweak = self.tweak;
                xor(block, tweak);
                self.tweak = next_tweak(&self.tweak);
            }
            crypt(&self.cipher, blocks);
            for (block, tweak) in blocks.iter_mut().zip(&tweaks) {
                xor(block, tweak);
            }
        }
    }

    fn update(&mut self, output: &mut [u8], mut input: &[u8], crypt: Crypt<C>) -> usize {
        let mut written = 0;
        if !self.partial.filled().is_empty() {
            let Some(block) = self.partial.fill(&mut input) else {
                return 0;
            };
            if let Some(mut previous) = self.last.replace(block) {
                self.crypt_blocks(core::slice::from_mut(&mut previous), crypt);
                output[..BLOCK_SIZE].copy_from_slice(&previous);
                written = BLOCK_SIZE;
            }
        }

        let (full, mut rest) = input.as_chunks::<BLOCK_SIZE>();
        if let Some((&last, full)) = full.split_last() {
            let previous = self.last.replace(last);
            let count = full.len() + usize::from(previous.is_some());
            let output = &mut output[written..written + count * BLOCK_SIZE];
            let blocks = output.as_chunks_mut::<BLOCK_SIZE>().0;
            for (output, input) in blocks.iter_mut().zip(previous.iter().chain(full)) {
                *output = *input;
            }
            self.crypt_blocks(blocks, crypt);
            written += count * BLOCK_SIZE;
        }
        self.partial.fill(&mut rest);
        written
    }

    fn finish(self, output: &mut [u8], crypt: Crypt<C>, decrypts: bool) -> usize {
        let mut last = self.last.expect("XTS needs at least one full block");
        let rest = self.partial.filled();
        if rest.is_empty() {
            self.crypt_with(&mut last, &self.tweak, crypt);
            output[..BLOCK_SIZE].copy_from_slice(&last);
            return BLOCK_SIZE;
        }

        // Decryption sees the two last blocks in the other order.
        let mut tweaks = [self.tweak, next_tweak(&self.tweak)];
        if decrypts {
            tweaks.reverse();
        }
        self.crypt_with(&mut last, &tweaks[0], crypt);
        let mut stolen = last;
        stolen[..rest.len()].copy_from_slice(rest);
        self.crypt_with(&mut stolen, &tweaks[1], crypt);

        let len = BLOCK_SIZE + rest.len();
        output[..BLOCK_SIZE].copy_from_slice(&stolen);
        output[BLOCK_SIZE..len].copy_from_slice(&last[..rest.len()]);
        len
    }
}

macro_rules! xts {
    ($name:ident, $doc:literal, $crypt:ident, $one_shot:ident, $decrypts:literal) => {
        #[doc = $doc]
        #[derive(Clone, Debug)]
        pub struct $name<C>(Xts<C>);

        impl<C: BlockCipher> $name<C> {
            /// Creates the mode from the data cipher and the tweak cipher.
            pub fn new(cipher: C, tweak_cipher: &impl BlockCipher, iv: &Block) -> Self {
                Self(Xts::new(cipher, tweak_cipher, iv))
            }

            /// Processes input and returns how many bytes of `output` it wrote.
            ///
            /// The last full block and what follows it stay back until
            /// `finish`.
            pub fn update(&mut self, output: &mut [u8], input: &[u8]) -> usize {
                self.0.update(output, input, C::$crypt)
            }

            /// Writes the rest and returns its length, which is below 32.
            ///
            /// # Panics
            ///
            /// Panics if the whole input was shorter than a block.
            #[doc(alias = "Finalize")]
            pub fn finish(self, output: &mut [u8]) -> usize {
                self.0.finish(output, C::$crypt, $decrypts)
            }

            /// Processes a whole message into `output` of the same length.
            pub fn $one_shot(mut self, output: &mut [u8], input: &[u8]) {
                assert_eq!(output.len(), input.len());
                let written = self.update(output, input);
                self.finish(&mut output[written..]);
            }
        }
    };
}

xts!(
    XtsEncryptor,
    "Encrypts a stream in XTS mode with ciphertext stealing.",
    encrypt_blocks,
    encrypt,
    false
);
xts!(
    XtsDecryptor,
    "Decrypts a stream in XTS mode with ciphertext stealing.",
    decrypt_blocks,
    decrypt,
    true
);
