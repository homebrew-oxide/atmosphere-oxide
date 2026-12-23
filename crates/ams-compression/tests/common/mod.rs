// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_util::TinyMt;

/// Returns data with new bytes, repeated bytes and copies of earlier data.
pub fn random_data(random: &mut TinyMt, size: usize) -> Vec<u8> {
    let mut next = |count: usize| random.next_u32() as usize % count;
    let mut data = Vec::new();
    while data.len() < size {
        let count = 1 + next(40);
        match next(4) {
            0 => data.extend((0..count).map(|_| next(256) as u8)),
            1 => data.extend((0..count).map(|_| b'a' + next(20).min(next(20)) as u8)),
            2 => data.extend([next(256) as u8].repeat(count * count)),
            _ if data.is_empty() => {}
            _ => {
                let start = next(data.len());
                let end = data.len().min(start + count);
                data.extend_from_within(start..end);
            }
        }
    }
    data.truncate(size);
    data
}
