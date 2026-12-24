// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use crate::bytes::{ByteArray, clear, xor};
use crate::cipher::{BLOCK_SIZE, Block, BlockCipher, KeyInit};

const RESEED_INTERVAL: u32 = 0x7FFF_FFF0;
// The largest key is 32 bytes long.
const MAX_SEED_SIZE: usize = 32 + BLOCK_SIZE;

/// Why [`CtrDrbg::generate`] did not return random bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrbgError {
    /// The request is larger than [`CtrDrbg::MAX_REQUEST_SIZE`].
    RequestTooLarge,
    /// The generator needs new entropy before it can go on.
    ReseedRequired,
}

/// The CTR_DRBG random number generator of NIST SP 800-90A.
///
/// Without a derivation function the entropy must be [`Self::SEED_SIZE`]
/// bytes of full entropy. `with_derivation` takes entropy of any size.
#[derive(Clone, Debug)]
pub struct CtrDrbg<C: KeyInit> {
    /// Has the expanded key, because small stacks have no room to expand it for every request.
    cipher: C,
    counter: Block,
    reseed_counter: u32,
    derives: bool,
}

/// CBC-MAC over the input of the derivation function.
struct Bcc<'c, C> {
    cipher: &'c C,
    chain: Block,
    offset: usize,
}

impl<C: BlockCipher> Bcc<'_, C> {
    fn update(&mut self, mut data: &[u8]) {
        while !data.is_empty() {
            let count = data.len().min(BLOCK_SIZE - self.offset);
            let (head, rest) = data.split_at(count);
            xor(&mut self.chain[self.offset..], head);
            self.offset += count;
            data = rest;
            if self.offset == BLOCK_SIZE {
                self.flush();
            }
        }
    }

    fn flush(&mut self) {
        if self.offset > 0 {
            self.cipher.encrypt_block(&mut self.chain);
            self.offset = 0;
        }
    }
}

impl<C: KeyInit> CtrDrbg<C> {
    pub const SEED_SIZE: usize = C::Key::LEN + BLOCK_SIZE;
    pub const MAX_REQUEST_SIZE: usize = (1 << 19) / 8;

    /// Creates a generator from full entropy.
    ///
    /// # Panics
    ///
    /// Panics if the entropy is not [`Self::SEED_SIZE`] bytes long or if the
    /// personalization is longer.
    #[doc(alias = "Initialize")]
    pub fn new(entropy: &[u8], personalization: &[u8]) -> Self {
        Self::from_seed(Self::seed(entropy, personalization), false)
    }

    /// Creates a generator that derives its seeds from inputs of any size.
    pub fn with_derivation(entropy: &[u8], nonce: &[u8], personalization: &[u8]) -> Self {
        Self::from_seed(Self::derive_seed([entropy, nonce, personalization]), true)
    }

    fn from_seed(mut seed: [u8; MAX_SEED_SIZE], derives: bool) -> Self {
        let mut drbg = Self {
            cipher: C::new(&C::Key::ZERO),
            counter: [0; BLOCK_SIZE],
            reseed_counter: 1,
            derives,
        };
        drbg.update_state(&seed);
        clear(&mut seed);
        drbg
    }

    /// Mixes in new entropy with the size rules of the constructor.
    #[doc(alias = "Reseed")]
    pub fn reseed(&mut self, entropy: &[u8], additional: &[u8]) {
        let mut seed = if self.derives {
            Self::derive_seed([entropy, additional, &[]])
        } else {
            Self::seed(entropy, additional)
        };
        self.update_state(&seed);
        clear(&mut seed);
        self.reseed_counter = 1;
    }

    /// Fills `output` with random bytes.
    ///
    /// # Panics
    ///
    /// Panics without a derivation function if `additional` is longer than the
    /// seed.
    #[doc(alias = "Generate")]
    pub fn generate(&mut self, output: &mut [u8], additional: &[u8]) -> Result<(), DrbgError> {
        if output.len() > Self::MAX_REQUEST_SIZE {
            return Err(DrbgError::RequestTooLarge);
        }
        if self.reseed_counter > RESEED_INTERVAL {
            return Err(DrbgError::ReseedRequired);
        }

        if additional.is_empty() {
            self.fill(output, &[]);
        } else {
            self.fill_with_additional(output, additional);
        }
        self.reseed_counter += 1;
        Ok(())
    }

    // Requests without additional input do not need the stack for its seed.
    #[inline(never)]
    fn fill_with_additional(&mut self, output: &mut [u8], additional: &[u8]) {
        let mut seed = [0; MAX_SEED_SIZE];
        if self.derives {
            seed = Self::derive_seed([additional, &[], &[]]);
        } else {
            seed[..Self::SEED_SIZE][..additional.len()].copy_from_slice(additional);
        }
        self.update_state(&seed);
        self.fill(output, &seed);
        clear(&mut seed);
    }

    fn fill(&mut self, output: &mut [u8], seed: &[u8]) {
        for chunk in output.chunks_mut(BLOCK_SIZE) {
            let block = self.next_block();
            chunk.copy_from_slice(&block[..chunk.len()]);
        }
        self.update_state(seed);
    }

    fn next_block(&mut self) -> Block {
        self.counter = u128::from_be_bytes(self.counter)
            .wrapping_add(1)
            .to_be_bytes();
        let mut block = self.counter;
        self.cipher.encrypt_block(&mut block);
        block
    }

    /// Changes the key and the counter. An empty seed counts as zeros.
    fn update_state(&mut self, seed: &[u8]) {
        let mut state = [0; MAX_SEED_SIZE];
        for chunk in state[..Self::SEED_SIZE].chunks_mut(BLOCK_SIZE) {
            let block = self.next_block();
            chunk.copy_from_slice(&block[..chunk.len()]);
        }
        xor(&mut state, seed);
        let (new_key, counter) = state[..Self::SEED_SIZE].split_at(C::Key::LEN);
        let mut key = C::Key::ZERO;
        key.as_mut().copy_from_slice(new_key);
        self.cipher.set_key(&key);
        self.counter.copy_from_slice(counter);
        clear(key.as_mut());
        clear(&mut state);
    }

    fn seed(entropy: &[u8], extra: &[u8]) -> [u8; MAX_SEED_SIZE] {
        assert!(extra.len() <= Self::SEED_SIZE, "input longer than the seed");
        let mut seed = [0; MAX_SEED_SIZE];
        seed[..Self::SEED_SIZE].copy_from_slice(entropy);
        xor(&mut seed, extra);
        seed
    }

    // Callers that never derive a seed do not need the stack for it.
    #[inline(never)]
    fn derive_seed(inputs: [&[u8]; 3]) -> [u8; MAX_SEED_SIZE] {
        let size: usize = inputs.iter().map(|input| input.len()).sum();
        let mut key = C::Key::ZERO;
        for (i, byte) in key.as_mut().iter_mut().enumerate() {
            *byte = i as u8;
        }
        let mut cipher = C::new(&key);

        let mut seed = [0; MAX_SEED_SIZE];
        for (i, chunk) in seed[..Self::SEED_SIZE].chunks_mut(BLOCK_SIZE).enumerate() {
            let mut bcc = Bcc {
                cipher: &cipher,
                chain: [0; BLOCK_SIZE],
                offset: 0,
            };
            bcc.update(&(i as u32).to_be_bytes());
            bcc.flush();
            bcc.update(&(size as u32).to_be_bytes());
            bcc.update(&(Self::SEED_SIZE as u32).to_be_bytes());
            inputs.iter().for_each(|input| bcc.update(input));
            bcc.update(&[0x80]);
            bcc.flush();
            chunk.copy_from_slice(&bcc.chain[..chunk.len()]);
        }

        let (new_key, last) = seed[..Self::SEED_SIZE].split_at(C::Key::LEN);
        key.as_mut().copy_from_slice(new_key);
        let mut block = [0; BLOCK_SIZE];
        block.copy_from_slice(last);
        cipher.set_key(&key);
        for chunk in seed[..Self::SEED_SIZE].chunks_mut(BLOCK_SIZE) {
            cipher.encrypt_block(&mut block);
            chunk.copy_from_slice(&block[..chunk.len()]);
        }
        clear(key.as_mut());
        seed
    }
}
