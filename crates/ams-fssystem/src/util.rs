// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the storages share.

use ams_fs::QueryRangeInfo;
use ams_results::{Result, fs};

/// Rounds down to a multiple of `alignment`, a power of two.
pub const fn align_down(value: i64, alignment: i64) -> i64 {
    value & !(alignment - 1)
}

/// Rounds up to a multiple of `alignment`, a power of two. The result wraps at the end of the range.
pub const fn align_up(value: i64, alignment: i64) -> i64 {
    align_down(value.wrapping_add(alignment - 1), alignment)
}

pub const fn is_aligned(value: i64, alignment: i64) -> bool {
    value & (alignment - 1) == 0
}

/// Checks that offset and size are multiples of `alignment`, a power of two.
pub fn check_alignment(offset: i64, size: i64, alignment: i64) -> Result {
    if !is_aligned(offset | size, alignment) {
        return Err(fs::INVALID_ARGUMENT.into());
    }
    Ok(())
}

/// Checks the output of a [`QUERY_RANGE`](ams_fs::OperationId::QUERY_RANGE).
pub fn check_query_output(output: &[u8]) -> Result {
    match output.len() == size_of::<QueryRangeInfo>() {
        true => Ok(()),
        false => Err(fs::INVALID_SIZE),
    }
}

/// Adds `info` to what the storage below has written to the output.
pub fn merge_query_output(output: &mut [u8], info: &QueryRangeInfo) -> Result {
    check_query_output(output)?;
    let mut merged: QueryRangeInfo = bytemuck::pod_read_unaligned(output);
    merged.merge(info);
    output.copy_from_slice(bytemuck::bytes_of(&merged));
    Ok(())
}
