// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use alloc::vec::Vec;
use core::ops::Range;

use ams_fs::try_buffer;
use ams_results::{Result, fs};

/// Transfers of this size and less reach the storage or file in one piece.
const PIECE_SIZE_MAX: usize = 0x4_0000;

/// With less memory than this, transfers fail. Larger pieces have a multiple of this size.
const PIECE_SIZE_MIN: usize = 0x1000;

/// Checks what a client wants to transfer and returns the size.
pub fn check_transfer(offset: i64, size: i64, buffer_size: usize) -> Result<usize> {
    if offset < 0 {
        return Err(fs::INVALID_OFFSET);
    }
    usize::try_from(size)
        .ok()
        .filter(|&size| size <= buffer_size)
        .ok_or(fs::INVALID_SIZE)
}

/// Allocates a buffer for a transfer, or for a part of it if there is not enough memory.
pub fn allocate(size: usize) -> Result<Vec<u8>> {
    let mut size = size.min(PIECE_SIZE_MAX);
    loop {
        match try_buffer(size, fs::ALLOCATION_MEMORY_FAILED) {
            Err(_) if size > PIECE_SIZE_MIN => {
                size = (size / 2).next_multiple_of(PIECE_SIZE_MIN);
            }
            buffer => return buffer,
        }
    }
}

/// Splits a transfer into the parts that fit a buffer. An empty transfer has one part.
pub fn pieces(
    offset: i64,
    size: usize,
    piece_size: usize,
) -> Result<impl Iterator<Item = Range<usize>>> {
    // Everything below only sees the parts, so it could not find out.
    if offset.checked_add_unsigned(size as u64).is_none() {
        return Err(fs::OUT_OF_RANGE);
    }
    let count = size.div_ceil(piece_size.max(1)).max(1);
    Ok((0..count).map(move |index| {
        let start = index * piece_size;
        start..size.min(start + piece_size)
    }))
}

/// Runs an operation once more if the data were corrupted.
pub fn retry_for_data_corrupted<T>(mut operation: impl FnMut() -> Result<T>) -> Result<T> {
    match operation() {
        Err(error) if fs::DATA_CORRUPTED.contains(error) => operation(),
        result => result,
    }
}
