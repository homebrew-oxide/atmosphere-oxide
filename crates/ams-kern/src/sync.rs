// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Waiting for objects that can be signaled.

use ams_kern_base::{sched, thread};
use ams_kern_core::scheduler::{SyncKey, Timeout};
use ams_results::{Error, Result};

/// Why a wait has ended without a signal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WaitError {
    pub error: Error,
    /// The object with the error, for example a session that was closed.
    pub index: Option<usize>,
}

impl From<Error> for WaitError {
    fn from(error: Error) -> Self {
        Self { error, index: None }
    }
}

impl From<WaitError> for Error {
    fn from(error: WaitError) -> Self {
        error.error
    }
}

/// Waits until at least one of the objects is signaled, and returns the index of
/// one that is.
#[doc(alias = "KSynchronizationObject::Wait")]
pub fn wait(objects: &[SyncKey], timeout: Timeout) -> Result<usize, WaitError> {
    let ready = sched::lock().wait_objects(objects, timeout)?;
    if let Some(index) = ready {
        return Ok(index);
    }
    let status = thread::current().status();
    let index = status.synced_index();
    match status.wait_result() {
        Ok(()) => Ok(index.expect("the wait ended without an object")),
        Err(error) => Err(WaitError { error, index }),
    }
}
