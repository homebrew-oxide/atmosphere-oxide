// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Stopping because of an unexpected error.

use core::num::NonZeroU32;
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

use ams_results::{Error, Result};

static ABORT_RESULT: AtomicU32 = AtomicU32::new(0);

/// Panics because of an error that cannot be handled. The crash report shows the error.
#[doc(alias = "R_ABORT_UNLESS")]
#[cold]
#[track_caller]
pub fn abort_with(error: Error) -> ! {
    ABORT_RESULT.store(error.raw(), Relaxed);
    panic!("unexpected error {error}")
}

/// Returns the error of the last call to [`abort_with`], for the panic handler.
pub fn abort_result() -> Option<Error> {
    NonZeroU32::new(ABORT_RESULT.load(Relaxed)).map(Error::from_raw)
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
