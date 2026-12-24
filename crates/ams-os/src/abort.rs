// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Stopping because of an unexpected error.

use core::num::NonZeroU32;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

use ams_results::{Error, Result, os};

static ABORT_RESULT: AtomicU32 = AtomicU32::new(0);

/// Whether the last allocation failed.
static IS_OUT_OF_MEMORY: AtomicBool = AtomicBool::new(false);

/// Panics because of an error that cannot be handled. The crash report shows the error.
#[doc(alias = "R_ABORT_UNLESS")]
#[cold]
#[track_caller]
pub fn abort_with(error: Error) -> ! {
    ABORT_RESULT.store(error.raw(), Relaxed);
    panic!("unexpected error {error}")
}

/// Remembers whether an allocation worked.
///
/// Rust ends the program without a reason when one fails, so global allocators call this.
pub fn set_out_of_memory(is_out_of_memory: bool) {
    IS_OUT_OF_MEMORY.store(is_out_of_memory, Relaxed);
}

/// Returns the reason of a panic: the error of the last call to [`abort_with`], or else
/// [`os::OUT_OF_MEMORY`] if the last allocation failed.
pub fn abort_result() -> Option<Error> {
    let error = NonZeroU32::new(ABORT_RESULT.load(Relaxed)).map(Error::from_raw);
    error.or_else(|| IS_OUT_OF_MEMORY.load(Relaxed).then_some(os::OUT_OF_MEMORY))
}

/// Returns the value, or [aborts](abort_with) with the error.
#[doc(alias = "R_ABORT_UNLESS")]
#[track_caller]
#[inline]
pub fn expect_success<T>(result: Result<T>) -> T {
    match result {
        Ok(value) => value,
        Err(error) => abort_with(error),
    }
}
