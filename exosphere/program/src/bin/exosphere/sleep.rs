// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The memory that helps the console to sleep.

use core::{ptr, slice};

use ams_exo_arch::cache;
use ams_exo_boot::layout::*;
use ams_exo_se::Context;
use exosphere_program::smc::SleepMemory;

use crate::memory;

/// Access to the memory for the sleep, while no other core runs.
#[derive(Debug)]
pub struct Memory(());

impl Memory {
    /// # Safety
    ///
    /// There must be only one of these, and all other cores must be off.
    pub unsafe fn new() -> Self {
        Self(())
    }
}

const TZRAM_SIZE: usize = VIRTUAL_DRAM_SECURE_DATA_STORE_TZRAM.size() as usize;

impl SleepMemory for Memory {
    fn engine_context(&mut self) -> &mut Context {
        let region = VIRTUAL_DRAM_SECURE_DATA_STORE_SECURITY_ENGINE_STATE;
        let context = ptr::with_exposed_provenance_mut(region.start() as usize);
        // SAFETY: Only this value gives access to the region, which is aligned
        // and has the size of the context.
        unsafe { &mut *context }
    }

    fn secure_memory(&mut self) -> (&[u8], &mut [u8]) {
        // The start of the TZRAM is only for the time while the console is awake.
        let start = VIRTUAL_TZRAM_READ_ONLY_ALIAS.start() + PHYSICAL_TZRAM_VOLATILE.size();
        let secure = ptr::with_exposed_provenance(start as usize);
        let work = ptr::with_exposed_provenance_mut(VIRTUAL_IRAM_SC7_WORK.start() as usize);
        // SAFETY: The region is mapped. The caller does not change the memory
        // through its other address while it has the slice.
        let secure = unsafe { slice::from_raw_parts(secure, TZRAM_SIZE) };
        // SAFETY: Only this value gives access to the region.
        let work = unsafe { slice::from_raw_parts_mut(work, TZRAM_SIZE) };
        (secure, work)
    }

    fn store_work_memory(&mut self) {
        let store = VIRTUAL_DRAM_SECURE_DATA_STORE_TZRAM.start() as usize;
        // SAFETY: The regions are mapped and do not overlap, and only this value
        // gives access to them.
        unsafe { memory::copy_words(store, VIRTUAL_IRAM_SC7_WORK.start() as usize, TZRAM_SIZE) };
        cache::flush_range(store, TZRAM_SIZE);
    }

    fn load_sleep_firmware(&mut self, firmware: &[u8]) -> &[u8] {
        let region = VIRTUAL_IRAM_SC7_FIRMWARE;
        assert!(
            firmware.len() as u64 <= region.size(),
            "firmware is too big"
        );
        let target = ptr::with_exposed_provenance_mut(region.start() as usize);
        // SAFETY: Only this value gives access to the region, and the boot
        // processor is in reset.
        let target = unsafe { slice::from_raw_parts_mut(target, firmware.len()) };
        target.copy_from_slice(firmware);
        cache::flush_range(region.start() as usize, firmware.len());
        target
    }
}
