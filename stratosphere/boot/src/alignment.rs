// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

/// Returns the first `SIZE` bytes that start at a multiple of `alignment`.
///
/// # Panics
///
/// Panics if the memory is too small.
pub fn aligned<const SIZE: usize>(memory: &mut [u8], alignment: usize) -> &mut [u8; SIZE] {
    let address = memory.as_ptr().addr();
    let start = address.next_multiple_of(alignment) - address;
    memory[start..]
        .first_chunk_mut()
        .expect("too little memory")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_aligned_part() {
        let mut memory = [0u8; 3 * 64];
        for start in 0..64 {
            let part: &mut [u8; 64] = aligned(&mut memory[start..], 64);
            assert!(part.as_ptr().addr().is_multiple_of(64));
        }
    }

    #[test]
    #[should_panic = "too little memory"]
    fn needs_enough_memory() {
        let _: &mut [u8; 64] = aligned(&mut [0; 63], 1);
    }
}
