// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Where everything is in memory.

use core::marker::PhantomData;
use core::ptr;

use ams_common::FatalErrorContext;
use ams_display::PIXEL_COUNT;
use ams_exo_boot::SecureMonitorStorageConfiguration;
use ams_exo_boot::layout::{
    DRAM_PACKAGE2, MemoryRegion, PHYSICAL_DRAM_MONITOR_CONFIGURATION,
    PHYSICAL_IRAM_SECURE_MONITOR_DEBUG, PHYSICAL_MARIKO_PROGRAM_IMAGE, PHYSICAL_TZRAM,
};
use ams_fusee_core::package3::{self, Package3};
use ams_fusee_program::fatal;
use ams_fusee_program::horizon::{PROGRAM_AREA as PROGRAM_AREA_ADDRESS, PROGRAM_AREA_SIZE};
use bytemuck::Pod;

/// Memory for one purpose, with the type of its content.
pub struct Region<T> {
    address: usize,
    marker: PhantomData<fn() -> T>,
}

impl<T: Pod> Region<T> {
    const fn new(address: usize) -> Self {
        assert!(address.is_multiple_of(align_of::<T>()));
        Self {
            address,
            marker: PhantomData,
        }
    }

    /// Uses the start of the memory.
    const fn at(memory: MemoryRegion) -> Self {
        assert!(size_of::<T>() as u64 <= memory.size());
        Self::new(memory.start() as usize)
    }

    pub const fn address(&self) -> usize {
        self.address
    }

    const fn end(&self) -> usize {
        self.address + size_of::<T>()
    }

    /// # Safety
    ///
    /// The memory must work, and nothing else may use it as long as the reference
    /// is in use.
    pub unsafe fn get(&self) -> &'static mut T {
        let memory = ptr::with_exposed_provenance_mut(self.address);
        // SAFETY: The caller promises that the memory is there and free. Any
        // content is valid for this type.
        unsafe { &mut *memory }
    }
}

// The internal memory.
pub const PROGRAM_AREA: Region<[u8; PROGRAM_AREA_SIZE]> =
    Region::new(PROGRAM_AREA_ADDRESS as usize);
pub const DEBUG_CODE: Region<[u8; PHYSICAL_IRAM_SECURE_MONITOR_DEBUG.size() as usize]> =
    Region::at(PHYSICAL_IRAM_SECURE_MONITOR_DEBUG);
pub const REPORT: Region<FatalErrorContext> = Region::new(fatal::REPORT);
pub const TZRAM: Region<[u8; PHYSICAL_TZRAM.size() as usize]> = Region::at(PHYSICAL_TZRAM);

// The DRAM.
pub const MONITOR_CONFIGURATION: Region<SecureMonitorStorageConfiguration> =
    Region::at(PHYSICAL_DRAM_MONITOR_CONFIGURATION);
pub const MARIKO_FATAL: Region<[u8; Package3::MARIKO_FATAL.end - Package3::MARIKO_FATAL.start]> =
    Region::at(PHYSICAL_MARIKO_PROGRAM_IMAGE);
pub const PACKAGE2: Region<[u8; DRAM_PACKAGE2.size() as usize]> = Region::at(DRAM_PACKAGE2);
pub const PACKAGE3: Region<[u8; package3::SIZE]> = Region::new(0xC000_0000);
pub const FRAME_BUFFER: Region<[u32; PIXEL_COUNT]> = Region::new(PACKAGE3.end());
pub const HEAP: Region<[u8; 0x2000_0000]> = Region::new(0xC100_0000);

const _: () = {
    assert!(MONITOR_CONFIGURATION.end() <= MARIKO_FATAL.address);
    assert!(MARIKO_FATAL.end() <= PACKAGE2.address);
    assert!(PACKAGE2.end() <= PACKAGE3.address);
    assert!(FRAME_BUFFER.end() <= HEAP.address);
};
