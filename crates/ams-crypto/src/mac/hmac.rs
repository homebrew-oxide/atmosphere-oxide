// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use crate::bytes::clear;
use crate::hash::Digest;

/// The block size of SHA3-224.
const MAX_BLOCK_SIZE: usize = 144;

/// HMAC over a hash function.
#[derive(Clone, Debug)]
#[doc(alias = "HmacSha1Generator")]
#[doc(alias = "HmacSha256Generator")]
pub struct Hmac<H> {
    inner: H,
    outer: H,
}

impl<H: Digest> Hmac<H> {
    /// Creates the MAC with a key of any size.
    pub fn new(key: &[u8]) -> Self {
        const { assert!(H::BLOCK_SIZE <= MAX_BLOCK_SIZE) };
        let hashed;
        let key = if key.len() > H::BLOCK_SIZE {
            hashed = H::digest(key);
            hashed.as_ref()
        } else {
            key
        };

        let (mut inner, mut outer) = (H::new(), H::new());
        for (hash, pad) in [(&mut inner, 0x36), (&mut outer, 0x5C)] {
            let mut block = [pad; MAX_BLOCK_SIZE];
            for (byte, key) in block.iter_mut().zip(key) {
                *byte ^= key;
            }
            hash.update(&block[..H::BLOCK_SIZE]);
            clear(&mut block);
        }
        Self { inner, outer }
    }

    pub fn update(&mut self, data: &[u8]) {
        self.inner.update(data);
    }

    #[doc(alias = "GetMac")]
    pub fn finish(mut self) -> H::Output {
        self.outer.update(self.inner.finish().as_ref());
        self.outer.finish()
    }

    /// Returns the MAC of a whole message.
    #[doc(alias = "GenerateHmacSha1")]
    #[doc(alias = "GenerateHmacSha256")]
    pub fn mac(key: &[u8], data: &[u8]) -> H::Output {
        let mut hmac = Self::new(key);
        hmac.update(data);
        hmac.finish()
    }
}
