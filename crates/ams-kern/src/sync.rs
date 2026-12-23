// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Waiting for objects that can be signaled.

use ams_kern_base::{sched, thread};
use ams_kern_core::scheduler::{SyncKey, Timeout};
use ams_results::Result;

/// Waits until at least one of the objects is signaled, and returns the index of
/// one that is.
#[doc(alias = "KSynchronizationObject::Wait")]
pub fn wait(objects: &[SyncKey], timeout: Timeout) -> Result<usize> {
    let ready = sched::lock().wait_objects(objects, timeout)?;
    if let Some(index) = ready {
        return Ok(index);
    }
    let status = thread::current().status();
    status.wait_result()?;
    Ok(status
        .synced_index()
        .expect("the wait ended without an object"))
}
