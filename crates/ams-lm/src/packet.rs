// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The packets that logs consist of.
//!
//! A packet has a header and chunks. A chunk is a key and a size, both as LEB128, and the data. A
//! line of the log can need several packets. The first has [`PacketFlags::HEAD`] and the last has
//! [`PacketFlags::TAIL`].

use core::ops::Range;

use bitflags::bitflags;
use bytemuck::{Pod, Zeroable};

bitflags! {
    /// The place of a packet in its line.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
    #[repr(transparent)]
    pub struct PacketFlags: u8 {
        const HEAD = 1 << 0;
        const TAIL = 1 << 1;
        const LITTLE_ENDIAN = 1 << 2;
        const _ = !0;
    }
}

/// The start of a packet.
#[doc(alias = "LogPacketHeader")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub struct PacketHeader {
    /// The server fills this in.
    pub process_id: u64,
    pub thread_id: u64,
    pub flags: PacketFlags,
    pub reserved: u8,
    pub severity: u8,
    pub verbosity: u8,
    /// The size of all chunks.
    pub payload_size: u32,
}

impl PacketHeader {
    #[doc(alias = "LogPacketHeaderSize")]
    pub const SIZE: usize = size_of::<Self>();
}

const _: () = assert!(PacketHeader::SIZE == 0x18);

/// What a chunk has.
#[doc(alias = "LogDataChunkKey")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct ChunkKey(pub u64);

impl ChunkKey {
    pub const LOG_SESSION_BEGIN: Self = Self(0);
    pub const LOG_SESSION_END: Self = Self(1);
    pub const TEXT_LOG: Self = Self(2);
    pub const LINE_NUMBER: Self = Self(3);
    pub const FILE_NAME: Self = Self(4);
    pub const FUNCTION_NAME: Self = Self(5);
    pub const MODULE_NAME: Self = Self(6);
    pub const THREAD_NAME: Self = Self(7);
    pub const LOG_PACKET_DROP_COUNT: Self = Self(8);
    pub const USER_SYSTEM_CLOCK: Self = Self(9);
    pub const PROCESS_NAME: Self = Self(10);
}

/// A packet in a buffer.
#[derive(Clone, Copy, Debug)]
pub struct Packet<'a> {
    pub header: PacketHeader,
    /// The chunks, which can be damaged.
    pub payload: &'a [u8],
}

impl<'a> Packet<'a> {
    /// Returns the packet that fills all of the buffer.
    pub fn from_bytes(data: &'a [u8]) -> Option<Self> {
        let (header, range) = split_packet(data)?;
        (range.end == data.len()).then(|| Self {
            header,
            payload: &data[range],
        })
    }

    #[doc(alias = "ParseDataChunk")]
    pub fn chunks(&self) -> Chunks<'a> {
        Chunks(self.payload)
    }

    /// Returns the name of the module, which only the first packet of a line has.
    #[doc(alias = "ParseModuleName")]
    pub fn module_name(&self) -> Option<&'a [u8]> {
        if !self.header.flags.contains(PacketFlags::HEAD) {
            return None;
        }
        self.chunks()
            .find(|chunk| chunk.key == ChunkKey::MODULE_NAME)
            .map(|chunk| chunk.data)
    }
}

/// The packets in a buffer, up to the first one that is damaged.
#[doc(alias = "ParsePacket")]
#[derive(Clone, Debug)]
pub struct Packets<'a>(&'a [u8]);

impl<'a> Packets<'a> {
    pub const fn new(data: &'a [u8]) -> Self {
        Self(data)
    }
}

impl<'a> Iterator for Packets<'a> {
    type Item = Packet<'a>;

    fn next(&mut self) -> Option<Packet<'a>> {
        let (header, range) = split_packet(self.0)?;
        let payload = &self.0[range.clone()];
        self.0 = &self.0[range.end..];
        Some(Packet { header, payload })
    }
}

/// A part of a packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chunk<'a> {
    pub key: ChunkKey,
    pub data: &'a [u8],
}

/// The chunks of a packet, up to the first one that is damaged or not complete.
#[derive(Clone, Debug)]
pub struct Chunks<'a>(&'a [u8]);

impl<'a> Iterator for Chunks<'a> {
    type Item = Chunk<'a>;

    fn next(&mut self) -> Option<Chunk<'a>> {
        let (key, start, size) = split_chunk(self.0)?;
        let (_, rest) = self.0.split_at(start);
        let (data, rest) = rest.split_at_checked(usize::try_from(size).ok()?)?;
        self.0 = rest;
        Some(Chunk { key, data })
    }
}

/// Reads the header of the first packet, and returns it with the range of the chunks.
fn split_packet(data: &[u8]) -> Option<(PacketHeader, Range<usize>)> {
    let (header, payload) = data.split_at_checked(PacketHeader::SIZE)?;
    let header: PacketHeader = bytemuck::pod_read_unaligned(header);
    let size = usize::try_from(header.payload_size).ok()?;
    (size <= payload.len()).then(|| (header, PacketHeader::SIZE..PacketHeader::SIZE + size))
}

/// Returns the key of the first chunk, the start of its data and its size, which can be too large.
fn split_chunk(data: &[u8]) -> Option<(ChunkKey, usize, u64)> {
    let (key, key_size) = read_leb128(data)?;
    let (size, size_size) = read_leb128(&data[key_size..])?;
    Some((ChunkKey(key), key_size + size_size, size))
}

/// The size of the longest number.
const MAX_LEB128_SIZE: usize = u64::BITS as usize / 7;

/// Returns the number at the start of the data and how many bytes it has.
#[doc(alias = "ParseUleb128")]
fn read_leb128(data: &[u8]) -> Option<(u64, usize)> {
    let mut value = 0;
    for (index, &byte) in data.iter().take(MAX_LEB128_SIZE).enumerate() {
        value |= u64::from(byte & 0x7F) << (7 * index);
        if byte & 0x80 == 0 {
            return Some((value, index + 1));
        }
    }
    None
}

/// Adds seconds to all times in the packets of a buffer.
///
/// Programs do not know the time of the user, so they send the time since the start of the console.
#[doc(alias = "UpdateUserSystemClock")]
pub(crate) fn add_to_clocks(mut data: &mut [u8], seconds: i64) {
    while let Some((header, range)) = split_packet(data) {
        let (packet, rest) = data.split_at_mut(range.end);
        data = rest;
        if !header.flags.contains(PacketFlags::HEAD) {
            continue;
        }

        let mut payload = &mut packet[range.start..];
        while let Some((key, start, size)) = split_chunk(payload) {
            let (_, chunks) = payload.split_at_mut(start);
            let Some((chunk, rest)) = usize::try_from(size)
                .ok()
                .and_then(|size| chunks.split_at_mut_checked(size))
            else {
                break;
            };
            if key == ChunkKey::USER_SYSTEM_CLOCK
                && let Ok(time) = <&mut [u8; 8]>::try_from(chunk)
            {
                *time = i64::from_le_bytes(*time)
                    .wrapping_add(seconds)
                    .to_le_bytes();
            }
            payload = rest;
        }
    }
}

/// Finds the text in packets that come one after the other.
///
/// Text can go on in the next packet of the same thread. This remembers how much is missing.
#[doc(alias = "ParseTextLogWithContext")]
#[derive(Clone, Debug, Default)]
pub struct TextParser {
    process_id: u64,
    thread_id: u64,
    /// The bytes of the last chunk that are not there yet.
    missing: u64,
    ends_with_text: bool,
}

impl TextParser {
    pub const fn new() -> Self {
        Self {
            process_id: 0,
            thread_id: 0,
            missing: 0,
            ends_with_text: false,
        }
    }

    /// Calls `output` with each piece of the text in a packet.
    ///
    /// Drops packets in the middle of a line if the start was not the packet before.
    pub fn parse(&mut self, packet: &Packet<'_>, mut output: impl FnMut(&[u8])) {
        let payload = packet.payload;
        let read = |offset: usize, target: &mut [u8]| {
            let data = &payload[offset..];
            let size = data.len().min(target.len());
            target[..size].copy_from_slice(&data[..size]);
            size
        };
        self.find_text(&packet.header, payload.len(), read, |range| {
            output(&payload[range]);
        });
    }

    /// Calls `output` with the place of each piece of the text in a packet with `size` bytes of
    /// chunks, see [`Self::parse`].
    ///
    /// `read` copies chunks from an offset and returns how many bytes there were. The bytes can be
    /// different each time.
    pub(crate) fn find_text(
        &mut self,
        header: &PacketHeader,
        size: usize,
        read: impl Fn(usize, &mut [u8]) -> usize,
        mut output: impl FnMut(Range<usize>),
    ) {
        let mut offset = 0;
        if !header.flags.contains(PacketFlags::HEAD) {
            if (header.process_id, header.thread_id) != (self.process_id, self.thread_id) {
                return;
            }
            if self.missing > 0 {
                offset = end_of_chunk(0, self.missing, size);
                if self.ends_with_text {
                    output(0..offset);
                }
                self.missing -= offset as u64;
            }
        }
        if offset == size {
            return;
        }

        let mut missing = 0;
        let mut ends_with_text = false;
        let mut numbers = [0; 2 * MAX_LEB128_SIZE];
        while let Some((key, start, chunk_size)) = {
            let read_size = read(offset, &mut numbers);
            split_chunk(&numbers[..read_size])
        } {
            let start = offset + start;
            offset = end_of_chunk(start, chunk_size, size);
            let is_text = key == ChunkKey::TEXT_LOG;
            if offset == size {
                missing = chunk_size - (offset - start) as u64;
                ends_with_text = is_text;
            }
            if is_text {
                output(start..offset);
            }
        }

        if !header.flags.contains(PacketFlags::TAIL) {
            *self = Self {
                process_id: header.process_id,
                thread_id: header.thread_id,
                missing,
                ends_with_text,
            };
        }
    }
}

/// Returns the end of a chunk, or the end of the packet if that comes first.
fn end_of_chunk(start: usize, size: u64, packet_size: usize) -> usize {
    let rest = packet_size - start;
    start + usize::try_from(size).map_or(rest, |size| size.min(rest))
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;

    fn bytes(text: &str) -> Vec<u8> {
        let digits = text.trim_matches('-').as_bytes();
        let byte = |digits: &[u8]| u8::from_str_radix(str::from_utf8(digits).unwrap(), 16).unwrap();
        digits.chunks(2).map(byte).collect()
    }

    /// The results are from the C++ code of upstream.
    #[test]
    fn changes_clocks() {
        let mut lines = include_str!("../tests/clocks.txt").lines();
        while let (Some(line), Some(expected)) = (lines.next(), lines.next()) {
            let (seconds, data) = line
                .strip_prefix("clock ")
                .unwrap()
                .split_once(' ')
                .unwrap();
            let mut data = bytes(data);
            add_to_clocks(&mut data, seconds.parse().unwrap());
            assert_eq!(data, bytes(&expected[2..]));
        }
    }

    #[test]
    fn skips_damaged_packets() {
        let clock = |time: i64| {
            let mut chunk = [9, 8, 0, 0, 0, 0, 0, 0, 0, 0];
            chunk[2..].copy_from_slice(&time.to_le_bytes());
            chunk
        };
        let packet = |payload: &[u8]| {
            let header = PacketHeader {
                flags: PacketFlags::HEAD,
                payload_size: payload.len() as u32,
                ..PacketHeader::default()
            };
            [bytemuck::bytes_of(&header), payload].concat()
        };
        let mut data = [
            packet(&[9, 2, 1, 1, 9, 9]),
            packet(&[0x80]),
            packet(&clock(5)),
        ]
        .concat();
        let mut expected = data.clone();
        let start = expected.len() - 10;
        expected[start..].copy_from_slice(&clock(105));
        add_to_clocks(&mut data, 100);
        assert_eq!(data, expected);
    }
}
