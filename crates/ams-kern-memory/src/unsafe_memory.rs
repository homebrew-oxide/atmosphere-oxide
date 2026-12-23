// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Memory that debug tools get in addition to that of their process.

#![forbid(unsafe_code)]

use ams_kern_base::mutex::LightMutex;
use ams_results::{Error, svc};

/// How much of this memory there can be, and how much is in use.
#[derive(Debug, Default)]
#[doc(alias = "KUnsafeMemory")]
pub struct UnsafeMemory {
    sizes: LightMutex<Sizes>,
}

#[derive(Debug, Default)]
struct Sizes {
    limit: usize,
    current: usize,
}

impl UnsafeMemory {
    pub(crate) const fn new() -> Self {
        Self {
            sizes: LightMutex::new(Sizes {
                limit: 0,
                current: 0,
            }),
        }
    }

    #[doc(alias = "TryReserve")]
    pub(crate) fn reserve(&self, size: usize) -> Result<UnsafeReservation<'_>, Error> {
        let mut sizes = self.sizes.lock();
        let new = sizes.current.checked_add(size);
        let new = new.filter(|new| *new <= sizes.limit);
        sizes.current = new.ok_or(svc::LIMIT_REACHED)?;
        Ok(UnsafeReservation { memory: self, size })
    }

    pub(crate) fn release(&self, size: usize) {
        let mut sizes = self.sizes.lock();
        let new = sizes.current.checked_sub(size);
        sizes.current = new.expect("the memory is in use");
    }

    #[doc(alias = "GetLimitSize")]
    pub fn limit(&self) -> usize {
        self.sizes.lock().limit
    }

    #[doc(alias = "GetCurrentSize")]
    pub fn current(&self) -> usize {
        self.sizes.lock().current
    }

    /// Changes the limit, which cannot be less than what is in use.
    #[doc(alias = "SetLimitSize")]
    pub fn set_limit(&self, size: usize) -> Result<(), Error> {
        let mut sizes = self.sizes.lock();
        if size < sizes.current {
            return Err(svc::LIMIT_REACHED);
        }
        sizes.limit = size;
        Ok(())
    }
}

/// Memory that is released when this is dropped.
#[derive(Debug)]
pub(crate) struct UnsafeReservation<'a> {
    memory: &'a UnsafeMemory,
    size: usize,
}

impl UnsafeReservation<'_> {
    /// Keeps the memory in use. The caller has to release it.
    pub fn commit(mut self) {
        self.size = 0;
    }
}

impl Drop for UnsafeReservation<'_> {
    fn drop(&mut self) {
        if self.size != 0 {
            self.memory.release(self.size);
        }
    }
}
