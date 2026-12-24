// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Zstandard.
//!
//! The decoder needs a [`Workspace`] of 13 KiB, and less than 3 KiB of stack in an optimized build.
//! It has no window buffer, because the whole output is in memory. It has no buffer for literals
//! either: they are decoded when a sequence needs them.

mod bits;
mod encoder;
mod entropy;
mod huffman;
mod sequences;

pub use encoder::{Compressor, max_compressed_size};

use entropy::FseTable;
use huffman::{HuffmanTable, Literals};
use sequences::Sequences;

use crate::{Error, xxhash};

/// The variants of the format. They differ in the magic number and in the way tables for finite
/// state entropy are stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// The usual format, as in RFC 8878.
    Standard,
    /// The tables are stored with binary interpolative coding. Executables for newer systems use
    /// this.
    Bic,
}

impl Format {
    const fn magic(self) -> u32 {
        match self {
            Self::Standard => 0xFD2F_B528,
            Self::Bic => 0x4349_425A,
        }
    }
}

/// The tables of the decoder. Their contents do not matter between two calls.
#[doc(alias = "DecompressZstdWithBicWorkBufferSizeDefault")]
#[derive(Debug)]
pub struct Workspace {
    huffman: HuffmanTable,
    literal_lengths: FseTable<{ 1 << sequences::LITERAL_LENGTH_LOG }>,
    offsets: FseTable<{ 1 << sequences::OFFSET_LOG }>,
    match_lengths: FseTable<{ 1 << sequences::MATCH_LENGTH_LOG }>,
}

impl Workspace {
    /// Creates a workspace. It can be in a `static`.
    #[allow(
        clippy::new_without_default,
        reason = "a default value would go through the stack"
    )]
    pub const fn new() -> Self {
        Self {
            huffman: HuffmanTable::new(),
            literal_lengths: FseTable::new(),
            offsets: FseTable::new(),
            match_lengths: FseTable::new(),
        }
    }

    /// Forgets the tables, so that the first block of a frame cannot use them.
    fn reset(&mut self) {
        self.huffman.reset();
        self.literal_lengths.reset();
        self.offsets.reset();
        self.match_lengths.reset();
    }
}

/// Decompresses all frames in the input and returns the size of the output.
#[doc(alias = "DecompressZstd")]
#[doc(alias = "DecompressZstdWithBic")]
pub fn decompress(
    output: &mut [u8],
    input: &[u8],
    format: Format,
    workspace: &mut Workspace,
) -> Result<usize, Error> {
    decompress_from(&mut Separate { input, output }, 0, format, workspace)
}

/// Decompresses all frames from `input_start` to the end of a buffer to the start of the same
/// buffer, and returns the size of the output.
///
/// The output of a block must fit in front of the block. This is the case if the buffer is larger
/// than the output by the size of the largest block, 3 bytes for every block, and 18 bytes for
/// every frame.
///
/// # Panics
///
/// Panics if `input_start` is not inside of the buffer.
#[doc(alias = "DecompressZstdWithBic")]
pub fn decompress_in_place(
    buffer: &mut [u8],
    input_start: usize,
    format: Format,
    workspace: &mut Workspace,
) -> Result<usize, Error> {
    assert!(input_start <= buffer.len());
    decompress_from(&mut InPlace(buffer), input_start, format, workspace)
}

/// The input and the output, which can be in the same buffer.
trait Memory {
    /// Returns the output as far as it does not overwrite the input from `position` on, and this
    /// input.
    fn split(&mut self, position: usize) -> (&mut [u8], &[u8]);

    fn input(&mut self, position: usize) -> &[u8] {
        self.split(position).1
    }
}

struct Separate<'a> {
    input: &'a [u8],
    output: &'a mut [u8],
}

impl Memory for Separate<'_> {
    fn split(&mut self, position: usize) -> (&mut [u8], &[u8]) {
        (self.output, &self.input[position..])
    }
}

struct InPlace<'a>(&'a mut [u8]);

impl Memory for InPlace<'_> {
    fn split(&mut self, position: usize) -> (&mut [u8], &[u8]) {
        let (output, input) = self.0.split_at_mut(position);
        (output, input)
    }
}

/// Returns the little endian number in the first `size` bytes.
fn number(data: &[u8], size: usize) -> Result<u64, Error> {
    let mut bytes = [0; 8];
    bytes[..size].copy_from_slice(data.get(..size).ok_or(Error::Corrupted)?);
    Ok(u64::from_le_bytes(bytes))
}

/// Removes the first `size` bytes from `data`.
fn take<'a>(data: &mut &'a [u8], size: usize) -> Result<&'a [u8], Error> {
    data.split_off(..size).ok_or(Error::Corrupted)
}

/// Removes the first byte from `data`.
fn take_byte(data: &mut &[u8]) -> Result<u8, Error> {
    data.split_off_first().copied().ok_or(Error::Corrupted)
}

fn decompress_from(
    memory: &mut impl Memory,
    mut read: usize,
    format: Format,
    workspace: &mut Workspace,
) -> Result<usize, Error> {
    const SKIPPABLE_MAGIC: u32 = 0x184D_2A50;

    let mut position = 0;
    while !memory.input(read).is_empty() {
        let header = memory.input(read);
        let magic = number(header, 4).map_err(|_| Error::UnknownFormat)? as u32;
        if magic == format.magic() {
            position = decompress_frame(memory, &mut read, position, format, workspace)?;
        } else if magic & !0xF == SKIPPABLE_MAGIC {
            let size = 8 + number(&header[4..], 4)? as usize;
            if header.len() < size {
                return Err(Error::Corrupted);
            }
            read += size;
        } else {
            return Err(Error::UnknownFormat);
        }
    }
    Ok(position)
}

struct FrameHeader {
    size: usize,
    content_size: Option<u64>,
    has_checksum: bool,
    block_limit: usize,
}

const BLOCK_HEADER_SIZE: usize = 3;
const BLOCK_LIMIT: usize = 0x2_0000;

impl FrameHeader {
    fn parse(data: &[u8]) -> Result<Self, Error> {
        let descriptor = *data.get(4).ok_or(Error::Corrupted)?;
        let is_single_segment = descriptor & 1 << 5 != 0;
        if descriptor & 1 << 3 != 0 {
            return Err(Error::Unsupported);
        }
        let mut size = 5;
        let mut field = |field_size| {
            let field = number(data.get(size..).ok_or(Error::Corrupted)?, field_size);
            size += field_size;
            field
        };

        let window = match is_single_segment {
            true => None,
            false => {
                let window = field(1)?;
                let base = 1 << (10 + (window >> 3));
                Some(base + base / 8 * (window & 7))
            }
        };
        if field([0, 1, 2, 4][usize::from(descriptor & 3)])? != 0 {
            return Err(Error::Unsupported);
        }
        let content_size = match (descriptor >> 6, is_single_segment) {
            (0, false) => None,
            (0, true) => Some(field(1)?),
            (1, _) => Some(field(2)? + 0x100),
            (2, _) => Some(field(4)?),
            _ => Some(field(8)?),
        };
        let window = window.or(content_size).unwrap_or(0);
        Ok(Self {
            size,
            content_size,
            has_checksum: descriptor & 1 << 2 != 0,
            block_limit: window.min(BLOCK_LIMIT as u64) as usize,
        })
    }
}

/// Decompresses the frame at `read` to `start`, and returns the end of the output.
fn decompress_frame(
    memory: &mut impl Memory,
    read: &mut usize,
    start: usize,
    format: Format,
    workspace: &mut Workspace,
) -> Result<usize, Error> {
    let header = FrameHeader::parse(memory.input(*read))?;
    *read += header.size;
    workspace.reset();
    let mut repeated_offsets = [1, 4, 8];
    let mut position = start;
    loop {
        let block = number(memory.input(*read), BLOCK_HEADER_SIZE)? as usize;
        *read += BLOCK_HEADER_SIZE;
        let size = block >> 3;
        if size > header.block_limit {
            return Err(Error::Corrupted);
        }
        let (output, input) = memory.split(*read);
        let output = output.get_mut(start..).ok_or(Error::NoRoom)?;
        let done = position - start;
        let room = output.get_mut(done..).ok_or(Error::NoRoom)?;
        let (input_size, output_size) = match block >> 1 & 3 {
            0 => {
                let data = input.get(..size).ok_or(Error::Corrupted)?;
                let room = room.get_mut(..size).ok_or(Error::NoRoom)?;
                room.copy_from_slice(data);
                (size, size)
            }
            1 => {
                let byte = *input.first().ok_or(Error::Corrupted)?;
                room.get_mut(..size).ok_or(Error::NoRoom)?.fill(byte);
                (1, size)
            }
            2 => {
                let data = input.get(..size).ok_or(Error::Corrupted)?;
                let end =
                    decompress_block(output, done, data, format, workspace, &mut repeated_offsets)?;
                (size, end - done)
            }
            _ => return Err(Error::Corrupted),
        };
        if output_size > header.block_limit {
            return Err(Error::Corrupted);
        }
        *read += input_size;
        position += output_size;
        if block & 1 != 0 {
            break;
        }
    }

    let size = (position - start) as u64;
    if header.content_size.is_some_and(|expected| expected != size) {
        return Err(Error::Corrupted);
    }
    if header.has_checksum {
        let (output, input) = memory.split(*read);
        let expected = number(input, 4)? as u32;
        if xxhash::hash(&output[start..position]) as u32 != expected {
            return Err(Error::Corrupted);
        }
        *read += 4;
    }
    Ok(position)
}

/// Decompresses a block to `position` in the output of the frame, and returns the end.
fn decompress_block<'a>(
    output: &mut [u8],
    mut position: usize,
    mut block: &'a [u8],
    format: Format,
    workspace: &'a mut Workspace,
    repeated_offsets: &mut [usize; 3],
) -> Result<usize, Error> {
    let mut literals = Literals::parse(&mut block, format, &mut workspace.huffman)?;
    let sequences = Sequences::parse(
        block,
        format,
        &mut workspace.literal_lengths,
        &mut workspace.offsets,
        &mut workspace.match_lengths,
    )?;
    if let Some(mut sequences) = sequences {
        while let Some(sequence) = sequences.next(repeated_offsets)? {
            literals.read(output, &mut position, sequence.literals)?;
            crate::copy_match(output, position, sequence.offset, sequence.size)?;
            position += sequence.size;
        }
    }
    literals.finish(output, &mut position)?;
    Ok(position)
}
