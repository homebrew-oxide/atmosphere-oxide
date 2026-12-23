// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use super::{BATCH, BLOCK_SIZE, Block, BlockCipher, Partial};
use crate::bytes::{clear, xor};

/// A cipher and its hash key, ready to process messages in GCM mode.
#[derive(Clone, Debug)]
pub struct Gcm<C> {
    cipher: C,
    hash_key: u128,
}

impl<C: BlockCipher> Gcm<C> {
    pub fn new(cipher: C) -> Self {
        let mut hash_key = [0; BLOCK_SIZE];
        cipher.encrypt_block(&mut hash_key);
        Self {
            cipher,
            hash_key: u128::from_be_bytes(hash_key),
        }
    }

    /// Starts to encrypt a message. The usual size of the IV is 12 bytes.
    #[doc(alias = "Reset")]
    pub fn encrypt(&self, iv: &[u8]) -> GcmEncryptor<'_, C> {
        GcmEncryptor(State::new(self, iv))
    }

    /// Starts to decrypt a message.
    pub fn decrypt(&self, iv: &[u8]) -> GcmDecryptor<'_, C> {
        GcmDecryptor(State::new(self, iv))
    }
}

#[derive(Clone, Debug)]
struct Ghash {
    key: u128,
    state: u128,
    partial: Partial,
}

impl Ghash {
    const fn new(key: u128) -> Self {
        Self {
            key,
            state: 0,
            partial: Partial::new(),
        }
    }

    /// Multiplies in the field with the reflected bit order of GCM.
    fn add_block(&mut self, block: Block) {
        let x = self.state ^ u128::from_be_bytes(block);
        let mut multiple = self.key;
        self.state = 0;
        for bit in (0..u128::BITS).rev() {
            self.state ^= multiple & (x >> bit & 1).wrapping_neg();
            multiple = multiple >> 1 ^ (0xE1 << 120) & (multiple & 1).wrapping_neg();
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        while !data.is_empty() {
            if let Some(block) = self.partial.fill(&mut data) {
                self.add_block(block);
            }
        }
    }

    fn pad(&mut self) {
        let filled = self.partial.filled().len();
        if filled > 0 {
            self.update(&[0; BLOCK_SIZE][filled..]);
        }
    }

    /// Ends the hash with the sizes in bytes of the two inputs.
    fn finish(mut self, first: u64, second: u64) -> u128 {
        self.pad();
        self.add_block((u128::from(first * 8) << 64 | u128::from(second * 8)).to_be_bytes());
        self.state
    }
}

#[derive(Clone, Debug)]
struct State<'c, C> {
    gcm: &'c Gcm<C>,
    ghash: Ghash,
    initial_counter: u128,
    counter: u128,
    key_stream: Block,
    aad_size: u64,
    data_size: u64,
}

impl<'c, C: BlockCipher> State<'c, C> {
    fn new(gcm: &'c Gcm<C>, iv: &[u8]) -> Self {
        let initial_counter = if let Ok(iv) = <[u8; 12]>::try_from(iv) {
            let mut block = [0; BLOCK_SIZE];
            block[..12].copy_from_slice(&iv);
            u128::from_be_bytes(block) | 1
        } else {
            let mut ghash = Ghash::new(gcm.hash_key);
            ghash.update(iv);
            ghash.finish(0, iv.len() as u64)
        };
        Self {
            gcm,
            ghash: Ghash::new(gcm.hash_key),
            initial_counter,
            counter: initial_counter,
            key_stream: [0; BLOCK_SIZE],
            aad_size: 0,
            data_size: 0,
        }
    }

    fn update_aad(&mut self, aad: &[u8]) {
        assert_eq!(self.data_size, 0, "additional data comes first");
        self.aad_size += aad.len() as u64;
        self.ghash.update(aad);
    }

    /// Only the low 32 bits of the counter count, unlike in CTR mode.
    fn next_counter(&mut self) -> Block {
        let low = (self.counter as u32).wrapping_add(1);
        self.counter = self.counter & !0xFFFF_FFFF | u128::from(low);
        self.counter.to_be_bytes()
    }

    fn apply(&mut self, data: &mut [u8]) {
        if self.data_size == 0 {
            self.ghash.pad();
        }
        let used = (self.data_size % BLOCK_SIZE as u64) as usize;
        self.data_size += data.len() as u64;

        let mut data = data;
        if used > 0 {
            let count = data.len().min(BLOCK_SIZE - used);
            let (head, rest) = data.split_at_mut(count);
            xor(head, &self.key_stream[used..]);
            data = rest;
        }
        for chunk in data.chunks_mut(BATCH * BLOCK_SIZE) {
            let mut blocks = [[0; BLOCK_SIZE]; BATCH];
            let blocks = &mut blocks[..chunk.len().div_ceil(BLOCK_SIZE)];
            blocks.fill_with(|| self.next_counter());
            self.gcm.cipher.encrypt_blocks(blocks);
            xor(chunk, blocks.as_flattened());
            if let Some(last) = blocks.last() {
                self.key_stream = *last;
            }
        }
    }

    fn finish(mut self) -> Block {
        clear(&mut self.key_stream);
        let mut mac = self.initial_counter.to_be_bytes();
        self.gcm.cipher.encrypt_block(&mut mac);
        let hash = self.ghash.finish(self.aad_size, self.data_size);
        xor(&mut mac, &hash.to_be_bytes());
        mac
    }
}

/// Encrypts and authenticates a message in GCM mode.
#[derive(Clone, Debug)]
pub struct GcmEncryptor<'c, C>(State<'c, C>);

/// Decrypts a message in GCM mode. The caller compares the MAC.
#[derive(Clone, Debug)]
pub struct GcmDecryptor<'c, C>(State<'c, C>);

impl<C: BlockCipher> GcmEncryptor<'_, C> {
    /// Adds additional data, which comes before the first `update`.
    #[doc(alias = "UpdateAad")]
    pub fn update_aad(&mut self, aad: &[u8]) {
        self.0.update_aad(aad);
    }

    /// Encrypts `input` into `output` of the same length.
    #[doc(alias = "UpdateEncrypt")]
    pub fn update(&mut self, output: &mut [u8], input: &[u8]) {
        output.copy_from_slice(input);
        self.0.apply(output);
        self.0.ghash.update(output);
    }

    #[doc(alias = "GetMac")]
    pub fn finish(self) -> Block {
        self.0.finish()
    }
}

impl<C: BlockCipher> GcmDecryptor<'_, C> {
    /// Adds additional data, which comes before the first `update`.
    #[doc(alias = "UpdateAad")]
    pub fn update_aad(&mut self, aad: &[u8]) {
        self.0.update_aad(aad);
    }

    /// Decrypts `input` into `output` of the same length.
    ///
    /// The output is not authenticated before the MAC is checked.
    #[doc(alias = "UpdateDecrypt")]
    pub fn update(&mut self, output: &mut [u8], input: &[u8]) {
        output.copy_from_slice(input);
        self.0.apply(output);
        self.0.ghash.update(input);
    }

    #[doc(alias = "GetMac")]
    pub fn finish(self) -> Block {
        self.0.finish()
    }
}
