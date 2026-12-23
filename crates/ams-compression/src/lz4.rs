// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! LZ4.

use core::ops::Range;

use crate::{Error, copy_match};

/// Decompresses a block and returns the size of the output.
#[doc(alias = "DecompressLZ4")]
#[doc(alias = "LZ4_decompress_safe")]
pub fn decompress(output: &mut [u8], input: &[u8]) -> Result<usize, Error> {
    let end = input.len();
    decompress_from(&mut Separate { input, output }, 0..end)
}

/// Decompresses the block at `input` to the start of the same buffer, and returns the size of the
/// output.
///
/// # Panics
///
/// Panics if `input` is not inside of the buffer.
pub fn decompress_in_place(buffer: &mut [u8], input: Range<usize>) -> Result<usize, Error> {
    assert!(input.start <= input.end && input.end <= buffer.len());
    decompress_from(&mut InPlace(buffer), input)
}

/// The largest block in a frame.
pub const FRAME_BLOCK_SIZE: usize = 0x1_0000;

/// Decompresses a frame at the end of a buffer to its start, and returns the size of the output.
///
/// The frame must have independent blocks of up to 64 KiB, and no checksums. After an error the
/// buffer is zero.
///
/// # Panics
///
/// Panics if `input_start` is not inside of the buffer.
#[doc(alias = "DecompressLZ4Frame")]
pub fn decompress_frame_in_place(
    buffer: &mut [u8],
    input_start: usize,
    work: &mut [u8; FRAME_BLOCK_SIZE],
) -> Result<usize, Error> {
    let result = decompress_frame(buffer, input_start, work);
    if result.is_err() {
        buffer.fill(0);
    }
    result
}

fn decompress_frame(
    buffer: &mut [u8],
    input_start: usize,
    work: &mut [u8; FRAME_BLOCK_SIZE],
) -> Result<usize, Error> {
    const HEADER: [u8; 6] = [0x04, 0x22, 0x4D, 0x18, 0x60, 0x40];
    const HEADER_SIZE: usize = HEADER.len() + 1;
    const IS_RAW: u32 = 1 << 31;

    if !buffer[input_start..].starts_with(&HEADER) {
        return Err(Error::UnknownFormat);
    }
    let mut input = input_start + HEADER_SIZE;
    let mut output = 0;
    loop {
        let header = buffer.get(input..input + 4).ok_or(Error::Corrupted)?;
        let header = u32::from_le_bytes(header.try_into().expect("four bytes"));
        input += 4;
        if header == 0 {
            break;
        }
        let size = (header & !IS_RAW) as usize;
        let end = input + size;
        if size > FRAME_BLOCK_SIZE || end > buffer.len() {
            return Err(Error::Corrupted);
        }
        // The output of a block may overwrite the block, but not the next one.
        output += if header & IS_RAW != 0 {
            if output > input {
                return Err(Error::NoRoom);
            }
            buffer.copy_within(input..end, output);
            size
        } else {
            let block = &mut work[..size];
            block.copy_from_slice(&buffer[input..end]);
            let limit = end.min(output + FRAME_BLOCK_SIZE);
            let output = buffer.get_mut(output..limit).ok_or(Error::NoRoom)?;
            decompress(output, block)?
        };
        input = end;
    }
    match input == buffer.len() {
        true => Ok(output),
        false => Err(Error::Corrupted),
    }
}

/// The input and the output, which can be in the same buffer.
trait Memory {
    fn input(&self) -> &[u8];
    fn copy_literals(&mut self, input: Range<usize>, position: usize) -> Result<(), Error>;
    /// Returns the output as far as it does not overwrite the input from `input` on.
    fn output(&mut self, input: usize) -> &mut [u8];
}

struct Separate<'a> {
    input: &'a [u8],
    output: &'a mut [u8],
}

impl Memory for Separate<'_> {
    fn input(&self) -> &[u8] {
        self.input
    }

    fn copy_literals(&mut self, input: Range<usize>, position: usize) -> Result<(), Error> {
        let output = self.output.get_mut(position..position + input.len());
        output
            .ok_or(Error::NoRoom)?
            .copy_from_slice(&self.input[input]);
        Ok(())
    }

    fn output(&mut self, _input: usize) -> &mut [u8] {
        self.output
    }
}

struct InPlace<'a>(&'a mut [u8]);

impl Memory for InPlace<'_> {
    fn input(&self) -> &[u8] {
        self.0
    }

    fn copy_literals(&mut self, input: Range<usize>, position: usize) -> Result<(), Error> {
        if position > input.start {
            return Err(Error::NoRoom);
        }
        self.0.copy_within(input, position);
        Ok(())
    }

    fn output(&mut self, input: usize) -> &mut [u8] {
        &mut self.0[..input]
    }
}

fn decompress_from(memory: &mut impl Memory, input: Range<usize>) -> Result<usize, Error> {
    const MIN_MATCH: usize = 4;

    let Range {
        start: mut read,
        end,
    } = input;
    let mut position = 0;
    loop {
        let token = usize::from(byte(memory, &mut read, end)?);
        let size = length(memory, token >> 4, &mut read, end)?;
        if size > end - read {
            return Err(Error::Corrupted);
        }
        memory.copy_literals(read..read + size, position)?;
        read += size;
        position += size;
        if read == end {
            return Ok(position);
        }
        let low = byte(memory, &mut read, end)?;
        let offset = u16::from_le_bytes([low, byte(memory, &mut read, end)?]);
        let size = length(memory, token & 0xF, &mut read, end)? + MIN_MATCH;
        let output = memory.output(read);
        if position > output.len() {
            return Err(Error::NoRoom);
        }
        copy_match(output, position, offset.into(), size)?;
        position += size;
    }
}

fn byte(memory: &impl Memory, read: &mut usize, end: usize) -> Result<u8, Error> {
    if *read >= end {
        return Err(Error::Corrupted);
    }
    let byte = memory.input()[*read];
    *read += 1;
    Ok(byte)
}

fn length(
    memory: &impl Memory,
    first: usize,
    read: &mut usize,
    end: usize,
) -> Result<usize, Error> {
    let mut length = first;
    if first == 0xF {
        loop {
            let more = byte(memory, read, end)?;
            length += usize::from(more);
            if more != u8::MAX {
                break;
            }
        }
    }
    Ok(length)
}
