// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! BLZ, the compression of the segments of initial processes.

use crate::Error;

const FOOTER_SIZE: usize = 12;

/// Unpacks a segment in place, from its end to its start, and returns its size.
///
/// The packed data is at the start of the segment, which needs enough space for
/// the result. What is behind that stays as it is.
#[doc(alias = "BlzUncompress")]
pub fn decompress_in_place(segment: &mut [u8], packed_size: usize) -> Result<usize, Error> {
    unpack(segment, packed_size).ok_or(Error::Corrupted)
}

fn unpack(segment: &mut [u8], packed_size: usize) -> Option<usize> {
    let footer = segment.get(..packed_size)?.last_chunk::<FOOTER_SIZE>()?;
    let word = |index: usize| {
        let word = [0, 1, 2, 3].map(|byte| footer[index * 4 + byte]);
        u32::from_le_bytes(word) as usize
    };
    let (total_size, footer_size, added_size) = (word(0), word(1), word(2));

    // What is before this stays as it is.
    let start = packed_size.checked_sub(total_size)?;
    let data = &mut segment[start..];
    let mut input = total_size.checked_sub(footer_size)?;
    let mut output = total_size.checked_add(added_size)?;
    if output > data.len() {
        return None;
    }
    let size = start + output;
    while output > 0 {
        input = input.checked_sub(1)?;
        let mut flags = data[input];
        for _ in 0..8 {
            if output == 0 {
                break;
            }
            if flags & 0x80 != 0 {
                input = input.checked_sub(2)?;
                let token = u16::from_le_bytes([data[input], data[input + 1]]);
                let length = (usize::from(token >> 12) + 3).min(output);
                output -= length;
                let source = output + usize::from(token & 0xFFF) + 3;
                if source + length > data.len() {
                    return None;
                }
                data.copy_within(source..source + length, output);
            } else {
                input = input.checked_sub(1)?;
                output -= 1;
                data[output] = data[input];
            }
            flags <<= 1;
        }
    }
    Some(size)
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;

    fn text() -> Vec<u8> {
        let numbers = (0..400_u32).flat_map(|number| (number * number / 7).to_le_bytes());
        numbers.collect()
    }

    fn decompress(packed: &[u8], size: usize) -> Result<Vec<u8>, Error> {
        let mut segment = packed.to_vec();
        segment.resize(size.max(packed.len()), 0xEE);
        let size = decompress_in_place(&mut segment, packed.len())?;
        assert!(segment[size..].iter().all(|&byte| byte == 0xEE));
        segment.truncate(size);
        Ok(segment)
    }

    #[test]
    fn unpacks_segments() {
        let text = text();
        let packed = ams_pack::blz::compress(&text);
        assert!(packed.len() < text.len());
        assert_eq!(decompress(&packed, text.len()).as_ref(), Ok(&text));
        assert_eq!(decompress(&packed, text.len() + 3), Ok(text));
    }

    #[test]
    fn refuses_damaged_data() {
        let text = text();
        let packed = ams_pack::blz::compress(&text);
        assert_eq!(decompress(&packed, text.len() - 1), Err(Error::Corrupted));
        assert_eq!(decompress(&packed[..8], text.len()), Err(Error::Corrupted));
        for position in 0..packed.len() * 8 {
            let mut damaged = packed.clone();
            damaged[position / 8] ^= 1 << (position % 8);
            // The result does not matter, as long as there is one.
            let _ = decompress(&damaged, text.len());
        }
    }
}
