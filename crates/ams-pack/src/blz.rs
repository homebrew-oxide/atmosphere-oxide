// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The backwards LZ77 of KIP segments.
//!
//! The data is packed from its end, so that it can be unpacked in place. The
//! start of the data stays as it is if packing it would not help. The choices
//! are those of CUE's `blz`, which the devkitPro tools use.

use crate::fields::get_u32;
use crate::{Error, Result};

const WINDOW: usize = 0x1002;
const MIN_MATCH: usize = 3;
const MAX_MATCH: usize = 0x12;
const FOOTER: usize = 12;

/// The longest match for `data[at..]` as (length, distance). Matches that
/// overlap themselves are not used. The nearest of equal ones wins.
fn longest_match(data: &[u8], at: usize) -> (usize, usize) {
    let mut best = (MIN_MATCH - 1, 0);
    for distance in MIN_MATCH..=at.min(WINDOW) {
        let limit = MAX_MATCH.min(distance).min(data.len() - at);
        // A longer match has to agree at the first byte that is new.
        if best.0 >= limit || data[at + best.0] != data[at + best.0 - distance] {
            continue;
        }
        let length = (0..limit)
            .take_while(|&i| data[at + i] == data[at + i - distance])
            .count();
        if length > best.0 {
            best = (length, distance);
            if length == MAX_MATCH {
                break;
            }
        }
    }
    best
}

pub fn compress(data: &[u8]) -> Vec<u8> {
    let mut reversed = data.to_vec();
    reversed.reverse();
    let mut packed = Vec::new();
    let mut flags = 0;
    let mut mask = 0u8;
    // Where to cut, as (packed, unpacked from the start), for the smallest sum.
    let mut cut = (0, data.len());
    let mut at = 0;
    while at < reversed.len() {
        mask >>= 1;
        if mask == 0 {
            flags = packed.len();
            packed.push(0);
            mask = 0x80;
        }
        let (mut length, distance) = longest_match(&reversed, at);
        // Take one byte instead if the match after it covers more.
        if length >= MIN_MATCH && at + length < reversed.len() {
            let useful = |length: usize| if length < MIN_MATCH { 1 } else { length };
            let after_match = useful(longest_match(&reversed, at + length).0);
            let after_byte = useful(longest_match(&reversed, at + 1).0);
            if length + after_match <= 1 + after_byte {
                length = 1;
            }
        }
        packed[flags] <<= 1;
        if length >= MIN_MATCH {
            at += length;
            packed[flags] |= 1;
            let distance = distance - MIN_MATCH;
            packed.push(((length - MIN_MATCH) << 4 | distance >> 8) as u8);
            packed.push(distance as u8);
        } else {
            packed.push(reversed[at]);
            at += 1;
        }
        if packed.len() + (data.len() - at) < cut.0 + cut.1 {
            cut = (packed.len(), data.len() - at);
        }
    }
    while mask > 1 {
        mask >>= 1;
        packed[flags] <<= 1;
    }
    packed.reverse();

    let (packed_size, plain_size) = cut;
    if packed_size == 0 || data.len() + 4 < (packed_size + plain_size).next_multiple_of(4) + 8 {
        let mut out = data.to_vec();
        out.resize(data.len().next_multiple_of(4) + 4, 0);
        return out;
    }
    let mut out = data[..plain_size].to_vec();
    out.extend_from_slice(&packed[packed.len() - packed_size..]);
    let end = out.len().next_multiple_of(4);
    let footer_size = FOOTER + end - out.len();
    out.resize(end, 0xFF);
    let packed_size = packed_size + footer_size;
    let added = data.len() - plain_size - packed_size;
    for value in [packed_size, footer_size, added] {
        out.extend_from_slice(&(value as u32).to_le_bytes());
    }
    out
}

/// Unpacks a segment whose unpacked size is `size`.
pub fn decompress(packed: &[u8], size: usize) -> Result<Vec<u8>> {
    let corrupted = || Error::new("the compressed data is damaged");
    let tail = packed.len().checked_sub(4).ok_or_else(corrupted)?;
    let added = get_u32(packed, tail)? as usize;
    let mut out = packed.to_vec();
    if added != 0 {
        let footer = packed.len().checked_sub(FOOTER).ok_or_else(corrupted)?;
        let start = packed
            .len()
            .checked_sub(get_u32(packed, footer)? as usize)
            .ok_or_else(corrupted)?;
        let mut from = packed
            .len()
            .checked_sub(get_u32(packed, footer + 4)? as usize)
            .ok_or_else(corrupted)?;
        if packed.len().checked_add(added) != Some(size) {
            return Err(corrupted());
        }
        out.resize(size, 0);
        let mut to = size;
        let take = |from: &mut usize| {
            *from = from
                .checked_sub(1)
                .filter(|&at| at >= start)
                .ok_or_else(corrupted)?;
            Ok::<_, Error>(*from)
        };
        while to > start {
            let mut flags = out[take(&mut from)?];
            for _ in 0..8 {
                if flags & 0x80 != 0 {
                    let high = out[take(&mut from)?];
                    let low = out[take(&mut from)?];
                    let token = usize::from(u16::from_le_bytes([low, high]));
                    let distance = (token & 0xFFF) + MIN_MATCH;
                    for _ in 0..(token >> 12) + MIN_MATCH {
                        if to == start {
                            break;
                        }
                        to -= 1;
                        out[to] = *out.get(to + distance).ok_or_else(corrupted)?;
                    }
                } else {
                    let at = take(&mut from)?;
                    to -= 1;
                    out[to] = out[at];
                }
                flags <<= 1;
                if to <= start {
                    break;
                }
            }
        }
    }
    if out.len() < size {
        return Err(corrupted());
    }
    out.truncate(size);
    Ok(out)
}
