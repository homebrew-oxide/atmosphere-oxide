// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use super::cbc_mac::CbcMac;
use crate::bytes::clear;
use crate::cipher::{BLOCK_SIZE, Block, BlockCipher};

/// CMAC over a block cipher.
#[derive(Clone, Debug)]
#[doc(alias = "Aes128CmacGenerator")]
pub struct Cmac<C> {
    cbc_mac: CbcMac<C>,
    sub_key: Block,
}

const fn double(block: &Block) -> Block {
    let value = u128::from_be_bytes(*block);
    ((value << 1) ^ (0x87 * (value >> 127))).to_be_bytes()
}

impl<C: BlockCipher> Cmac<C> {
    pub fn new(cipher: C) -> Self {
        let mut sub_key = [0; BLOCK_SIZE];
        cipher.encrypt_block(&mut sub_key);
        Self {
            cbc_mac: CbcMac::new(cipher),
            sub_key: double(&sub_key),
        }
    }

    pub fn update(&mut self, data: &[u8]) {
        self.cbc_mac.update(data);
    }

    #[doc(alias = "GetMac")]
    pub fn finish(mut self) -> Block {
        let buffered = self.cbc_mac.buffered();
        if buffered != BLOCK_SIZE {
            let mut padding = [0; BLOCK_SIZE];
            padding[0] = 0x80;
            self.cbc_mac.update(&padding[..BLOCK_SIZE - buffered]);
            self.sub_key = double(&self.sub_key);
        }
        self.cbc_mac.mask_buffer(&self.sub_key);
        clear(&mut self.sub_key);
        self.cbc_mac.finish()
    }

    /// Returns the MAC of a whole message.
    #[doc(alias = "GenerateAes128Cmac")]
    pub fn mac(cipher: C, data: &[u8]) -> Block {
        let mut cmac = Self::new(cipher);
        cmac.update(data);
        cmac.finish()
    }
}
