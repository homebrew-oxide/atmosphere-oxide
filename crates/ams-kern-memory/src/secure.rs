// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Memory that devices cannot reach.

#![forbid(unsafe_code)]

use ams_kern_base::mutex::InterruptMutex;
use ams_kern_core::address::{PAGE_SIZE, PhysicalAddress};
use ams_results::{Error, svc};
use ams_util::{KIB, MIB};

use crate::memory::KernelMemory;
use crate::pages::manager::Pool;

/// The alignment of the range that the memory controller protects.
const REGION_ALIGNMENT: usize = 128 * KIB;
const MAX_REGION_SIZE: usize = 512 * MIB - REGION_ALIGNMENT;

/// The size of the memory that is always reserved for an applet.
#[doc(alias = "SecureAppletMemorySize")]
pub const APPLET_MEMORY_SIZE: usize = 4 * MIB;

/// Which protected memory is in use.
///
/// The system pool is always protected. There is one more range for the other
/// pools, and a fixed one for applets.
#[derive(Debug)]
pub(crate) struct SecureMemory {
    /// Protects a range, or nothing if its size is zero.
    protect: fn(PhysicalAddress, usize),
    region: InterruptMutex<Option<(PhysicalAddress, usize)>>,
    applet: InterruptMutex<Applet>,
}

#[derive(Debug)]
struct Applet {
    start: Option<PhysicalAddress>,
    is_used: bool,
}

impl SecureMemory {
    pub const fn new(protect: fn(PhysicalAddress, usize)) -> Self {
        Self {
            protect,
            region: InterruptMutex::new(None),
            applet: InterruptMutex::new(Applet {
                start: None,
                is_used: false,
            }),
        }
    }

    pub fn set_applet_memory(&self, start: PhysicalAddress) {
        self.applet.lock().start = Some(start);
    }

    /// Protects a range, unless there already is one.
    #[doc(alias = "SetSecureRegion")]
    fn protect(&self, start: PhysicalAddress, size: usize) -> bool {
        if size > MAX_REGION_SIZE
            || !start.is_aligned(REGION_ALIGNMENT)
            || !size.is_multiple_of(REGION_ALIGNMENT)
        {
            return false;
        }
        let mut region = self.region.lock();
        if region.is_some() {
            return false;
        }
        *region = Some((start, size));
        (self.protect)(start, size);
        true
    }

    /// # Panics
    ///
    /// Panics if another range is protected.
    fn unprotect(&self, start: PhysicalAddress, size: usize) {
        let mut region = self.region.lock();
        assert_eq!(*region, Some((start, size)));
        *region = None;
        (self.protect)(start, 0);
    }

    fn take_applet_memory(&self, size: usize) -> Result<PhysicalAddress, Error> {
        if !size.is_multiple_of(PAGE_SIZE) {
            return Err(svc::INVALID_SIZE);
        }
        if size > APPLET_MEMORY_SIZE {
            return Err(svc::OUT_OF_MEMORY);
        }
        let mut applet = self.applet.lock();
        let start = applet.start.expect("there is memory for an applet");
        if applet.is_used {
            return Err(svc::OUT_OF_MEMORY);
        }
        applet.is_used = true;
        Ok(start)
    }

    fn return_applet_memory(&self, start: PhysicalAddress) {
        let mut applet = self.applet.lock();
        assert!(applet.is_used && applet.start == Some(start));
        applet.is_used = false;
    }
}

/// Returns how much of `size` counts for the resource limit.
#[doc(alias = "CalculateRequiredSecureMemorySize")]
pub fn required_size(size: usize, pool: Pool) -> usize {
    // The memory for applets is reserved anyway.
    if pool == Pool::Applet { 0 } else { size }
}

const fn alignment(pool: Pool) -> usize {
    match pool {
        Pool::System => PAGE_SIZE,
        _ => REGION_ALIGNMENT,
    }
}

impl KernelMemory {
    #[doc(alias = "AllocateSecureMemory")]
    pub(crate) fn allocate_secure(
        &self,
        size: usize,
        pool: Pool,
    ) -> Result<PhysicalAddress, Error> {
        let secure = self.secure();
        if pool == Pool::Applet {
            return secure.take_applet_memory(size);
        }
        let alignment = alignment(pool);
        if !size.is_multiple_of(alignment) {
            return Err(svc::INVALID_SIZE);
        }
        let num_pages = size / PAGE_SIZE;
        let start = self
            .manager()
            .allocate_contiguous(num_pages, alignment / PAGE_SIZE, pool.into())
            .ok_or(svc::OUT_OF_MEMORY)?;
        if pool != Pool::System && !secure.protect(start, size) {
            self.manager().close(start, num_pages);
            return Err(svc::OUT_OF_MEMORY);
        }
        Ok(start)
    }

    /// # Panics
    ///
    /// Panics if the memory is not from [`KernelMemory::allocate_secure`].
    #[doc(alias = "FreeSecureMemory")]
    pub(crate) fn free_secure(&self, start: PhysicalAddress, size: usize, pool: Pool) {
        let secure = self.secure();
        match pool {
            Pool::Applet => return secure.return_applet_memory(start),
            Pool::System => {}
            _ => secure.unprotect(start, size),
        }
        self.manager().close(start, size / PAGE_SIZE);
    }
}
