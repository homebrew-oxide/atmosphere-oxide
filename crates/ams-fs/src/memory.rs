// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Allocations that can fail without stopping the program.

use alloc::alloc::AllocError;
use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;

use ams_results::{Error, Result};

/// Moves a value to the heap, or returns `error` when there is no memory.
#[doc(alias = "Newable")]
pub fn try_box<T>(value: T, error: impl Into<Error>) -> Result<Box<T>> {
    Box::try_new(value).map_err(|AllocError| error.into())
}

/// Moves a value to the heap for several owners, or returns `error` when there is no memory.
#[doc(alias = "AllocateShared")]
pub fn try_arc<T>(value: T, error: impl Into<Error>) -> Result<Arc<T>> {
    Arc::try_new(value).map_err(|AllocError| error.into())
}

/// Allocates zeros, or returns `error` when there is no memory.
#[doc(alias = "MakeUnique")]
pub fn try_buffer(size: usize, error: impl Into<Error>) -> Result<Vec<u8>> {
    let mut buffer = Vec::new();
    if buffer.try_reserve_exact(size).is_err() {
        return Err(error.into());
    }
    buffer.resize(size, 0);
    Ok(buffer)
}
