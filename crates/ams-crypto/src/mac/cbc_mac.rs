// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use crate::bytes::xor;
use crate::cipher::{BLOCK_SIZE, Block, BlockCipher};

/// CBC-MAC, which is only secure for messages of a known size.
///
/// The last block always waits, so that [`Cmac`](crate::Cmac) can mask it.
#[derive(Clone, Debug)]
pub struct CbcMac<C> {
    cipher: C,
    mac: Block,
    buffer: Block,
    buffered: usize,
}

impl<C: BlockCipher> CbcMac<C> {
    pub const fn new(cipher: C) -> Self {
        Self {
            cipher,
            mac: [0; BLOCK_SIZE],
            buffer: [0; BLOCK_SIZE],
            buffered: 0,
        }
    }

    /// Returns how much input waits, up to a full block.
    #[doc(alias = "GetBufferedDataSize")]
    pub const fn buffered(&self) -> usize {
        self.buffered
    }

    pub fn update(&mut self, mut data: &[u8]) {
        while !data.is_empty() {
            self.flush();
            let count = data.len().min(BLOCK_SIZE - self.buffered);
            let (head, rest) = data.split_at(count);
            self.buffer[self.buffered..self.buffered + count].copy_from_slice(head);
            self.buffered += count;
            data = rest;
        }
    }

    /// Fills up a started block with zeros.
    pub(crate) fn pad(&mut self) {
        if self.buffered > 0 {
            self.update(&[0; BLOCK_SIZE][self.buffered..]);
        }
    }

    #[doc(alias = "MaskBufferedData")]
    pub(crate) fn mask_buffer(&mut self, mask: &Block) {
        xor(&mut self.buffer, mask);
    }

    /// Returns the MAC. Input after the last full block is ignored.
    #[doc(alias = "GetMac")]
    pub fn finish(mut self) -> Block {
        self.flush();
        self.mac
    }

    fn flush(&mut self) {
        if self.buffered == BLOCK_SIZE {
            xor(&mut self.mac, &self.buffer);
            self.cipher.encrypt_block(&mut self.mac);
            self.buffered = 0;
        }
    }
}
