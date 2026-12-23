// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

/// Adds to a big-endian number, which starts again at zero when it gets too large.
pub fn add_counter<const N: usize>(counter: &mut [u8; N], value: u64) {
    let mut carry = value;
    for byte in counter.iter_mut().rev() {
        if carry == 0 {
            break;
        }
        let sum = u64::from(*byte) + (carry & 0xFF);
        *byte = sum as u8;
        carry = (carry >> 8) + (sum >> 8);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums_wrap_around() {
        let sum = |counter: u128, value| {
            let mut bytes = counter.to_be_bytes();
            add_counter(&mut bytes, value);
            u128::from_be_bytes(bytes)
        };
        for counter in [
            0,
            1,
            0xFF,
            u64::MAX.into(),
            1 << 64,
            u128::MAX - 1,
            u128::MAX,
        ] {
            for value in [0, 1, 0xFF, 0x100, 0x1234_5678_9ABC_DEF0, u64::MAX] {
                assert_eq!(sum(counter, value), counter.wrapping_add(value.into()));
            }
        }

        let mut short = [0xFF, 0xFE];
        add_counter(&mut short, 0x0102_0003);
        assert_eq!(short, [0, 1]);
    }
}
