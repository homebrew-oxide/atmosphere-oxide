// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Uncompresses the boot loader.
//!
//! The internal memory has room for the boot loader, but not for the compressed
//! data next to it. So the data is at the end of the memory, and the output
//! overwrites it step by step.

#![no_std]
#![forbid(unsafe_code)]

/// Uncompresses an LZ4 block at the end of `memory` to the start of it, until
/// there are `output_size` bytes or the input ends.
///
/// Returns nothing if the block is damaged, or if the output would overwrite
/// input that is still needed.
#[doc(alias = "Lz4Uncompressor")]
pub fn uncompress(memory: &mut [u8], input_size: usize, output_size: usize) -> Option<()> {
    let mut input = memory.len().checked_sub(input_size)?;
    let mut output = 0;
    let end = memory.len();

    loop {
        let control = take(memory, &mut input)?;

        let size = copy_size(memory, &mut input, control >> 4)?;
        let literals = input..input.checked_add(size)?;
        if literals.end > end || output > input {
            return None;
        }
        let size = size.min(output_size - output);
        memory.copy_within(literals.start..literals.start + size, output);
        output += size;
        input = literals.end;
        if output == output_size || input == end {
            return Some(());
        }

        let distance = u16::from_le_bytes([take(memory, &mut input)?, take(memory, &mut input)?]);
        let distance = usize::from(distance);
        let size = copy_size(memory, &mut input, control & 0xF)?.checked_add(4)?;
        let size = size.min(output_size - output);
        if distance == 0 || distance > output || output + size > input {
            return None;
        }
        // The source can overlap the output, which repeats it.
        for index in output..output + size {
            memory[index] = memory[index - distance];
        }
        output += size;
        if output == output_size {
            return Some(());
        }
    }
}

fn take(memory: &[u8], position: &mut usize) -> Option<u8> {
    let byte = *memory.get(*position)?;
    *position += 1;
    Some(byte)
}

#[doc(alias = "GetCopySize")]
fn copy_size(memory: &[u8], position: &mut usize, start: u8) -> Option<usize> {
    let mut size = usize::from(start);
    if start == 0xF {
        loop {
            let byte = take(memory, position)?;
            size = size.checked_add(usize::from(byte))?;
            if byte != 0xFF {
                break;
            }
        }
    }
    Some(size)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: usize = 0x200;

    /// Runs the function in memory that has the input at its end.
    fn run<const OUTPUT: usize>(input: &[u8]) -> Option<[u8; OUTPUT]> {
        let mut memory = [0xEE; SIZE];
        memory[SIZE - input.len()..].copy_from_slice(input);
        uncompress(&mut memory, input.len(), OUTPUT)?;
        // The output never goes on behind its end.
        assert!(
            memory[OUTPUT..SIZE - input.len()]
                .iter()
                .all(|byte| *byte == 0xEE)
        );
        Some(*memory.first_chunk().unwrap())
    }

    #[test]
    fn copies_literals_and_matches() {
        let input = b"\x43abcd\x02\0\x30xyz";
        assert_eq!(run(input), Some(*b"abcdcdcdcdcxyz"));
        // One byte repeats, for more than fits into the first length.
        let input = b"\x1Fa\x01\0\xFF\x02\x10b";
        let output: [u8; 278] = run(input).unwrap();
        assert_eq!(output[..277], [b'a'; 277]);
        assert_eq!(output[277], b'b');
        // The same for literals.
        let mut input = [b'-'; 2 + 20];
        input[..2].copy_from_slice(&[0xF0, 5]);
        assert_eq!(run(&input), Some([b'-'; 20]));
    }

    #[test]
    fn stops_when_the_output_is_full() {
        let input = b"\x43abcd\x02\0\x30xyz";
        assert_eq!(run(input), Some(*b"abcdcdcdcdcx"));
        assert_eq!(run(input), Some(*b"abcdcd"));
        assert_eq!(run(input), Some(*b"ab"));
    }

    #[test]
    fn refuses_damaged_input() {
        for input in [
            &b""[..],
            // The input ends in a length, in literals or in a distance.
            b"\xF0",
            b"\xF0\xFF",
            b"\x40abc",
            b"\x40abcd\x01",
            b"\x4Fabcd\x01\0",
            // The distance is zero or leads to before the output.
            b"\x40abcd\0\0\x10e",
            b"\x40abcd\x05\0\x10e",
            // The output gets to the input.
            b"\x1Fa\x01\0\xFF\xFF\x02\x10b",
        ] {
            assert_eq!(run::<SIZE>(input), None, "{input:?}");
        }
        assert_eq!(uncompress(&mut [0; 4], 5, 4), None);
    }
}
