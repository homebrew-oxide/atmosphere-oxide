// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Waiting for objects that can be signaled.

use core::fmt;

use ams_kern_base::mutex::LightMutexGuard;
use ams_kern_base::slab::Object;
use ams_kern_base::{sched, thread};
use ams_kern_core::scheduler::{MAX_OBJECTS, SyncKey, Timeout};
use ams_results::{Error, Result};

use crate::object::Waitable;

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
pub fn wait(objects: &[SyncKey], timeout: Timeout) -> Result<usize, WaitError> {
    wait_each(objects.iter().copied(), timeout)
}

#[doc(alias = "KSynchronizationObject::Wait")]
fn wait_each(
    objects: impl ExactSizeIterator<Item = SyncKey> + Clone,
    timeout: Timeout,
) -> Result<usize, WaitError> {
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

/// The memory for [`WaitObjects`]. The stack of a thread in the kernel is too small
/// for it.
#[derive(Debug)]
pub(crate) struct Places([Option<Waitable>; MAX_OBJECTS]);

impl Places {
    pub(crate) const EMPTY: Self = Self([const { None }; _]);
}

/// Objects that the current thread waits for. They cannot disappear in the meantime.
#[doc(alias = "GetSynchronizationObjectBuffer")]
pub struct WaitObjects<'a> {
    places: LightMutexGuard<'a, Places>,
    count: usize,
}

impl<'a> WaitObjects<'a> {
    pub(crate) fn new(places: LightMutexGuard<'a, Places>) -> Self {
        Self { places, count: 0 }
    }

    /// # Panics
    ///
    /// Panics if there are already [`MAX_OBJECTS`].
    pub fn push(&mut self, object: Waitable) {
        self.places.0[self.count] = Some(object);
        self.count += 1;
    }

    fn objects(&self) -> &[Option<Waitable>] {
        &self.places.0[..self.count]
    }

    /// Returns an object if it has the type.
    pub fn get<T: Object>(&self, index: usize) -> Option<&T> {
        self.objects().get(index)?.as_ref()?.get()
    }

    /// Waits as [`wait`] does.
    pub fn wait(&self, timeout: Timeout) -> Result<usize, WaitError> {
        let keys = self.objects().iter().map(|object| {
            let object = object.as_ref();
            object.expect("the place has an object").key()
        });
        wait_each(keys, timeout)
    }
}

impl fmt::Debug for WaitObjects<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list()
            .entries(self.objects().iter().flatten())
            .finish()
    }
}

impl Drop for WaitObjects<'_> {
    fn drop(&mut self) {
        self.places.0[..self.count].fill_with(|| None);
    }
}
