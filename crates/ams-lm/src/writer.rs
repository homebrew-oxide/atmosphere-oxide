// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use ams_diag::Severity;
use ams_os::thread;

use crate::{ChunkKey, PacketFlags, PacketHeader};

/// Text is only cut between characters, so there must be room for the longest one.
const MAX_CHARACTER_SIZE: usize = 4;

/// Writes the packets of a line of the log.
///
/// Whenever the buffer is full, and at the end, `send` gets a packet. It returns whether it could
/// send the packet.
#[doc(alias("LogPacketTransmitter", "LogPacketTransmitterBase"))]
pub struct PacketWriter<'a, F: FnMut(&[u8]) -> bool> {
    header: PacketHeader,
    buffer: &'a mut [u8],
    /// The size of the packet, with the space for its header.
    size: usize,
    is_tail: bool,
    send: F,
}

impl<'a, F: FnMut(&[u8]) -> bool> PacketWriter<'a, F> {
    /// Starts a packet of the current thread with both ends of a line.
    pub fn new(buffer: &'a mut [u8], severity: Severity, verbosity: u8, send: F) -> Self {
        assert!(
            buffer.len() >= PacketHeader::SIZE,
            "the buffer is too small"
        );
        Self {
            header: PacketHeader {
                thread_id: thread::current().id(),
                flags: PacketFlags::HEAD | PacketFlags::LITTLE_ENDIAN,
                severity: severity as u8,
                verbosity,
                ..PacketHeader::default()
            },
            buffer,
            size: PacketHeader::SIZE,
            is_tail: true,
            send,
        }
    }

    pub fn with_process_id(mut self, process_id: u64) -> Self {
        self.header.process_id = process_id;
        self
    }

    /// Sets which ends of the line the packets have.
    pub fn with_ends(mut self, is_head: bool, is_tail: bool) -> Self {
        self.header.flags.set(PacketFlags::HEAD, is_head);
        self.is_tail = is_tail;
        self
    }

    /// Sends the packet, unless it is empty.
    pub fn flush(&mut self, is_tail: bool) -> bool {
        if self.size == PacketHeader::SIZE {
            return true;
        }
        self.header.flags.set(PacketFlags::TAIL, is_tail);
        self.header.payload_size = (self.size - PacketHeader::SIZE) as u32;
        self.buffer[..PacketHeader::SIZE].copy_from_slice(bytemuck::bytes_of(&self.header));
        let is_sent = (self.send)(&self.buffer[..self.size]);
        self.header.flags.remove(PacketFlags::HEAD);
        self.size = PacketHeader::SIZE;
        is_sent
    }

    /// Returns how much data a chunk can have without a new packet.
    #[doc(alias = "GetPushableDataSize")]
    fn room(&self, key_size: usize) -> usize {
        let remaining = self.buffer.len() - self.size;
        if remaining < key_size + 2 {
            return 0;
        }
        let remaining = remaining - key_size;
        let mut size_size = 1;
        let mut limit = 0x80;
        while limit + size_size - 1 < remaining {
            size_size += 1;
            limit <<= 7;
        }
        remaining - size_size
    }

    #[doc(alias = "PushUleb128")]
    fn push_leb128(&mut self, mut value: u64) {
        loop {
            let byte = (value & 0x7F) as u8;
            value >>= 7;
            self.buffer[self.size] = byte | if value > 0 { 0x80 } else { 0 };
            self.size += 1;
            if value == 0 {
                return;
            }
        }
    }

    /// Adds data in as many chunks as it needs. `cut` returns the size of the next piece, which is
    /// at most its second argument.
    fn push_pieces(
        &mut self,
        key: ChunkKey,
        mut data: &[u8],
        min_size: usize,
        cut: impl Fn(&[u8], usize) -> usize,
    ) {
        let key_size = leb128_size(key.0);
        loop {
            let mut room = self.room(key_size);
            if room < min_size {
                self.flush(false);
                room = self.room(key_size);
                assert!(room >= min_size, "the buffer is too small");
            }
            let size = cut(data, room.min(data.len()));
            let (piece, rest) = data.split_at(size);
            self.push_leb128(key.0);
            self.push_leb128(size as u64);
            self.buffer[self.size..][..size].copy_from_slice(piece);
            self.size += size;
            data = rest;
            if data.is_empty() {
                return;
            }
        }
    }

    /// Adds a chunk, or several if there is not enough room.
    ///
    /// # Panics
    ///
    /// Panics if the buffer has no room for one byte of data.
    #[doc(alias = "PushDataChunk")]
    pub fn push(&mut self, key: ChunkKey, data: &[u8]) {
        self.push_pieces(key, data, 1, |_, size| size);
    }

    /// Adds text, and only cuts it between characters.
    ///
    /// # Panics
    ///
    /// Panics if the buffer has no room for the longest character.
    #[doc(alias = "PushDataChunk")]
    pub fn push_text(&mut self, key: ChunkKey, text: &str) {
        self.push_pieces(key, text.as_bytes(), MAX_CHARACTER_SIZE, |rest, size| {
            let start = text.len() - rest.len();
            text.floor_char_boundary(start + size) - start
        });
    }
}

impl<F: FnMut(&[u8]) -> bool> Drop for PacketWriter<'_, F> {
    fn drop(&mut self) {
        self.flush(self.is_tail);
    }
}

impl<F: FnMut(&[u8]) -> bool> fmt::Debug for PacketWriter<'_, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PacketWriter")
            .field("header", &self.header)
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

#[doc(alias = "GetRequiredSizeToPushUleb128")]
const fn leb128_size(value: u64) -> usize {
    let bits = u64::BITS - (value | 1).leading_zeros();
    bits.div_ceil(7) as usize
}
