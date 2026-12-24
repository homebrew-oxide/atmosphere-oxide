// SPDX-License-Identifier: IJG
// Copyright (C) 1991-2020, Thomas G. Lane, Guido Vollbeding.

use alloc::vec::Vec;

use crate::huffman::DecodeTable;
use crate::markers::marker;
use crate::{Result, zeroed};

const BUFFER_SIZE: usize = 0x800;

/// The least number of bits after a refill.
#[doc(alias = "MIN_GET_BITS")]
const MIN_BITS: u32 = u64::BITS - 7;

/// Reads the bytes of a file, and the bits between its markers.
///
/// After its end, a file has as many end markers as somebody reads.
pub struct Input<R> {
    read: R,
    buffer: Vec<u8>,
    start: usize,
    end: usize,
    is_at_end: bool,
    /// A marker that was found but not handled yet. There are no bits after it.
    #[doc(alias = "unread_marker")]
    pub marker: Option<u8>,
    bits: u64,
    bit_count: u32,
    /// Whether somebody needed more bits than there are. The missing ones are zeros.
    #[doc(alias = "insufficient_data")]
    is_short: bool,
}

impl<R: FnMut(&mut [u8]) -> usize> Input<R> {
    pub fn new(read: R) -> Result<Self> {
        Ok(Self {
            read,
            buffer: zeroed(BUFFER_SIZE)?,
            start: 0,
            end: 0,
            is_at_end: false,
            marker: None,
            bits: 0,
            bit_count: 0,
            is_short: false,
        })
    }

    pub fn byte(&mut self) -> u8 {
        if self.start == self.end {
            self.start = 0;
            if !self.is_at_end {
                self.end = (self.read)(&mut self.buffer).min(BUFFER_SIZE);
                self.is_at_end = self.end == 0;
            }
            if self.is_at_end {
                self.buffer[..2].copy_from_slice(&[0xFF, marker::END_OF_IMAGE]);
                self.end = 2;
            }
        }
        let byte = self.buffer[self.start];
        self.start += 1;
        byte
    }

    /// Reads a number of two bytes.
    pub fn number(&mut self) -> u16 {
        u16::from_be_bytes([self.byte(), self.byte()])
    }

    /// Returns the next marker, and skips everything before it.
    pub fn next_marker(&mut self) -> u8 {
        if let Some(marker) = self.marker.take() {
            return marker;
        }
        loop {
            while self.byte() != 0xFF {}
            match self.byte_after_fill() {
                0 => {}
                marker => return marker,
            }
        }
    }

    /// Any number of 0xFF can be before a marker.
    fn byte_after_fill(&mut self) -> u8 {
        loop {
            match self.byte() {
                0xFF => {}
                byte => return byte,
            }
        }
    }

    /// Goes on after a marker for a restart.
    ///
    /// If the expected one is not there, this looks for a place where the data fits again. This may
    /// need several calls, so the marker can still be there afterwards. Then there are no bits until
    /// the next call.
    #[doc(alias = "read_restart_marker")]
    #[doc(alias = "jpeg_resync_to_restart")]
    pub fn restart(&mut self, expected: u8) {
        const PREVIOUS: [u8; 2] = [6, 7];
        const NEXT: [u8; 2] = [1, 2];

        self.bits = 0;
        self.bit_count = 0;
        loop {
            let found = self.next_marker();
            let distance = found.wrapping_sub(marker::RESTART + expected) & 7;
            let is_restart = (marker::RESTART..marker::RESTART + 8).contains(&found);
            if found < marker::BASELINE_FRAME || is_restart && PREVIOUS.contains(&distance) {
                continue;
            }
            if !is_restart || NEXT.contains(&distance) {
                self.marker = Some(found);
            } else {
                self.is_short = false;
            }
            return;
        }
    }

    pub fn is_short(&self) -> bool {
        self.is_short
    }

    /// Reads as many bits as possible, and zeros if there are fewer than `needed`.
    #[doc(alias = "jpeg_fill_bit_buffer")]
    fn refill(&mut self, needed: u32) {
        while self.bit_count < MIN_BITS && self.marker.is_none() {
            let byte = match self.byte() {
                0xFF => match self.byte_after_fill() {
                    0 => 0xFF,
                    marker => {
                        self.marker = Some(marker);
                        break;
                    }
                },
                byte => byte,
            };
            self.bits = self.bits << 8 | u64::from(byte);
            self.bit_count += 8;
        }
        if self.bit_count < needed {
            self.is_short = true;
            self.bits <<= MIN_BITS - self.bit_count;
            self.bit_count = MIN_BITS;
        }
    }

    /// Reads up to 16 bits.
    pub fn bits(&mut self, count: u32) -> u32 {
        if self.bit_count < count {
            self.refill(count);
        }
        self.bit_count -= count;
        (self.bits >> self.bit_count) as u32 & ((1 << count) - 1)
    }

    /// Reads a signed number whose size in bits is known.
    #[doc(alias = "HUFF_EXTEND")]
    pub fn signed(&mut self, size: u32) -> i32 {
        if size == 0 {
            return 0;
        }
        let value = self.bits(size) as i32;
        match value >> (size - 1) {
            0 => value - (1 << size) + 1,
            _ => value,
        }
    }

    /// Reads the next symbol, or zero if there is no such code.
    #[doc(alias = "jpeg_huff_decode")]
    pub fn symbol(&mut self, table: &DecodeTable) -> u8 {
        const PEEK: u32 = DecodeTable::PEEK_BITS;

        if self.bit_count < PEEK {
            self.refill(0);
        }
        let mut length = 1;
        if self.bit_count >= PEEK {
            let next = (self.bits >> (self.bit_count - PEEK)) as u8;
            if let Some((length, symbol)) = table.short_code(next) {
                self.bit_count -= length;
                return symbol;
            }
            length = PEEK + 1;
        }
        let mut code = self.bits(length);
        while length <= 16 {
            if let Some(symbol) = table.symbol(code, length) {
                return symbol;
            }
            code = code << 1 | self.bits(1);
            length += 1;
        }
        0
    }
}
