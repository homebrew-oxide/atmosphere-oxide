// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

pub(crate) mod md5;
pub(crate) mod sha1;
pub(crate) mod sha256;
pub(crate) mod sha3;

use crate::bytes::ByteArray;

/// A hash function.
pub trait Digest: Clone {
    const HASH_SIZE: usize = Self::Output::LEN;
    const BLOCK_SIZE: usize;
    /// The DER prefix of the hash in a PKCS #1 signature.
    const ASN1_IDENTIFIER: &'static [u8];

    type Output: ByteArray;

    fn new() -> Self;

    #[doc(alias = "Update")]
    fn update(&mut self, data: &[u8]);

    #[doc(alias = "GetHash")]
    fn finish(self) -> Self::Output;

    /// Returns the hash of a whole message.
    fn digest(data: &[u8]) -> Self::Output {
        let mut hash = Self::new();
        hash.update(data);
        hash.finish()
    }
}

/// Selects the portable implementation of a hash.
#[derive(Clone, Copy, Debug)]
pub enum Software {}

/// The input buffer of the hashes with 64-byte blocks and a length at the end.
#[derive(Clone, Debug)]
pub(crate) struct Buffer {
    block: [u8; 64],
    len: usize,
}

impl Buffer {
    pub const fn new() -> Self {
        Self {
            block: [0; 64],
            len: 0,
        }
    }

    pub const fn len(&self) -> usize {
        self.len
    }

    pub fn data(&self) -> &[u8] {
        &self.block[..self.len]
    }

    pub fn update(&mut self, mut data: &[u8], mut compress: impl FnMut(&[[u8; 64]])) {
        if self.len > 0 {
            let count = data.len().min(64 - self.len);
            let (head, rest) = data.split_at(count);
            self.block[self.len..self.len + count].copy_from_slice(head);
            self.len += count;
            data = rest;
            if self.len < 64 {
                return;
            }
            compress(core::slice::from_ref(&self.block));
        }
        let (blocks, rest) = data.as_chunks();
        if !blocks.is_empty() {
            compress(blocks);
        }
        self.block[..rest.len()].copy_from_slice(rest);
        self.len = rest.len();
    }

    /// Adds the padding and the encoded message length.
    pub fn finish(&mut self, length: [u8; 8], mut compress: impl FnMut(&[[u8; 64]])) {
        self.block[self.len] = 0x80;
        self.block[self.len + 1..].fill(0);
        if self.len >= 56 {
            compress(core::slice::from_ref(&self.block));
            self.block.fill(0);
        }
        self.block[56..].copy_from_slice(&length);
        compress(core::slice::from_ref(&self.block));
    }
}
