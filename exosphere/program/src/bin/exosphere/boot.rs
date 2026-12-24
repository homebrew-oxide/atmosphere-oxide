// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The part of the monitor that only runs once. The linker puts it into memory
//! that has another use later.

use core::hint::black_box;
use core::mem::offset_of;
use core::{ptr, slice};

use ams_exo_arch::{cache, translation};
use ams_exo_boot::layout::*;
use ams_exo_boot::{
    BootConfig, BootloaderState, SecureMonitorParameters, SecureMonitorState,
    SecureMonitorStorageConfiguration, VolatileKeys,
};
use ams_exo_soc::fuse::SocType;
use bytemuck::Zeroable;
use exosphere_program::Monitor;
use exosphere_program::boot::BootMemory;

use crate::inputs::HAS_KEYS;
use crate::platform::{Processor, engine, page_tables};
use crate::{MONITOR, memory};

/// Starts the monitor and brings the kernel into memory.
#[doc(alias = "Main")]
pub extern "C" fn boot() {
    // The compiler must not see the value, or it leaves the rest out.
    assert!(black_box(HAS_KEYS), "built without keys");
    let mut monitor = MONITOR.lock();
    let is_mariko = monitor.devices.fuses.hardware_type().soc_type() == SocType::Mariko;
    if is_mariko {
        // SAFETY: This replaces the driver for Erista, which nothing has used yet.
        monitor.devices.engine = unsafe { engine(true) };
    }
    set_up(&mut monitor);
    monitor.boot(&mut Memory);
}

// The stack is small, so the configuration must be gone before the other steps.
#[inline(never)]
fn set_up(monitor: &mut Monitor<Processor>) {
    monitor.setup_first(&storage_configuration());
}

/// Returns the configuration that the boot loader has left in DRAM.
fn storage_configuration() -> SecureMonitorStorageConfiguration {
    let mut configuration = SecureMonitorStorageConfiguration::zeroed();
    let words = bytemuck::cast_slice_mut(bytemuck::bytes_of_mut(&mut configuration));
    // SAFETY: DRAM is mapped, and the boot loader is done with the page.
    unsafe {
        memory::read_words(PHYSICAL_DRAM_MONITOR_CONFIGURATION.start() as usize, words);
    }
    configuration
}

const PARAMETERS: usize = VIRTUAL_DEVICE_BOOTLOADER_PARAMS.start() as usize;

/// Access to the memory for the boot. It relies on the boot loader, which says
/// when it is done with each part.
struct Memory;

impl Memory {
    /// # Panics
    ///
    /// Panics if the boot loader can still change the memory.
    fn expect(&self, state: BootloaderState) {
        assert!(self.bootloader_state() >= state, "memory is not ready");
    }
}

impl BootMemory for Memory {
    fn keys(&self) -> &VolatileKeys {
        let keys = ptr::with_exposed_provenance(PHYSICAL_IRAM_BOOT_CODE_KEYS.start() as usize);
        // SAFETY: The keys are a part of this program. Only `finish` changes them.
        unsafe { &*keys }
    }

    fn parameters(&self) -> SecureMonitorParameters {
        let mut parameters = SecureMonitorParameters::zeroed();
        let words = bytemuck::cast_slice_mut(bytemuck::bytes_of_mut(&mut parameters));
        // SAFETY: The region is mapped, and it is only used like this.
        unsafe { memory::read_words(PARAMETERS, words) };
        parameters
    }

    fn bootloader_state(&self) -> BootloaderState {
        let state = PARAMETERS + offset_of!(SecureMonitorParameters, bootloader_state);
        // SAFETY: The region is mapped, and it is only used like this.
        BootloaderState(unsafe { memory::read_word(state) })
    }

    fn set_initialized(&mut self) {
        let state = PARAMETERS + offset_of!(SecureMonitorParameters, secmon_state);
        // SAFETY: The region is mapped, and it is only used like this.
        unsafe { memory::write_word(state, SecureMonitorState::INITIALIZED.0) };
        ams_exo_arch::core::synchronize_shared_data();
    }

    fn clear_boot_code(&mut self) {
        let region = PHYSICAL_IRAM_BOOT_CODE_CODE;
        // SAFETY: The code there has only run before this program.
        unsafe { memory::clear(region.start() as usize, region.size() as usize) };
        cache::flush_range(region.start() as usize, region.size() as usize);
    }

    fn read_boot_config(&self, config: &mut BootConfig) {
        self.expect(BootloaderState::LOADED_BOOT_CONFIG);
        let start = PHYSICAL_IRAM_BOOT_CONFIG.start() as usize;
        cache::flush_range(start, size_of::<BootConfig>());
        let words = bytemuck::cast_slice_mut(bytemuck::bytes_of_mut(config));
        // SAFETY: The region is mapped, and it is only used like this.
        unsafe { memory::read_words(start, words) };
    }

    fn store_warmboot_firmware(&mut self) {
        self.expect(BootloaderState::INITIALIZED_DRAM);
        let source = PHYSICAL_IRAM_WARMBOOT_BIN.start() as usize;
        let target = VIRTUAL_DRAM_SECURE_DATA_STORE_WARMBOOT_FIRMWARE;
        let size = target.size() as usize;
        cache::flush_range(source, size);
        // SAFETY: The regions are mapped and only used like this.
        unsafe { memory::copy_words(target.start() as usize, source, size) };
    }

    fn load_fatal_program(&mut self, soc_type: SocType) {
        self.expect(BootloaderState::INITIALIZED_DRAM);
        let image = PHYSICAL_MARIKO_PROGRAM_IMAGE;
        let (source, size) = (image.start() as usize, image.size() as usize);
        if soc_type == SocType::Mariko {
            let target = VIRTUAL_TZRAM_MARIKO_PROGRAM.start() as usize;
            // SAFETY: Mariko has the TZRAM. The regions are only used like this.
            unsafe { memory::copy_words(target, source, size) };
            cache::flush_range(target, size);
        } else {
            page_tables().unmap_fatal_program();
        }
        // SAFETY: Nothing needs the image any more.
        unsafe { memory::clear(source, size) };
        cache::flush_range(source, size);
        translation::synchronize();
    }

    fn write_gpu_carveout(&mut self, distance: usize, words: &[u32]) {
        self.expect(BootloaderState::INITIALIZED_DRAM);
        assert!(size_of_val(words) <= distance && distance as u64 <= DRAM_GPU_CARVEOUT.size());
        let start = DRAM_GPU_CARVEOUT.end() as usize - distance;
        for (index, word) in words.iter().enumerate() {
            // SAFETY: The word is in the carveout, which is only used like this.
            unsafe { memory::write_word(start + index * size_of::<u32>(), *word) };
        }
        cache::flush_range(start, size_of_val(words));
    }

    fn package2(&self, size: usize) -> &[u8] {
        self.expect(BootloaderState::LOADED_PACKAGE2);
        assert!(size as u64 <= DRAM_PACKAGE2.size(), "package 2 is too big");
        let start = DRAM_PACKAGE2.start() as usize;
        cache::flush_range(start, size);
        // SAFETY: The region is mapped. The boot loader does not change it any
        // more, and `package2_payload` needs this value for itself.
        unsafe { slice::from_raw_parts(ptr::with_exposed_provenance(start), size) }
    }

    fn package2_payload(&mut self, source: usize, offset: u32, size: usize) -> (&mut [u8], &[u8]) {
        self.expect(BootloaderState::LOADED_PACKAGE2);
        let source = MemoryRegion::new(DRAM_PACKAGE2.start() + source as u64, size as u64);
        let target = MemoryRegion::new(
            DRAM_PACKAGE2_PAYLOADS.start() + u64::from(offset),
            size as u64,
        );
        assert!(DRAM_PACKAGE2.contains(&source), "package 2 is too big");
        let is_free = DRAM.contains(&target)
            && !overlaps(&target, &DRAM_PACKAGE2)
            && !overlaps(&target, &PHYSICAL_DRAM_SECURE_DATA_STORE);
        assert!(is_free, "wrong place for a part of package 2");
        let output = ptr::with_exposed_provenance_mut(target.start() as usize);
        let input = ptr::with_exposed_provenance(source.start() as usize);
        // SAFETY: The region is in DRAM and apart from the other one. The result
        // borrows this value, so there is no other reference.
        let output = unsafe { slice::from_raw_parts_mut(output, size) };
        // SAFETY: As above.
        let input = unsafe { slice::from_raw_parts(input, size) };
        (output, input)
    }

    fn finish(&mut self) {
        cache::flush_data();
        cache::invalidate_instructions();
        let keys = PHYSICAL_IRAM_BOOT_CODE_KEYS;
        // SAFETY: This borrows the value, so there is no reference to the keys.
        unsafe { memory::clear(keys.start() as usize, keys.size() as usize) };
        cache::flush_range(keys.start() as usize, keys.size() as usize);
        let tables = page_tables();
        tables.unmap_physical();
        tables.unmap_dram();
        translation::synchronize();
    }
}

const fn overlaps(first: &MemoryRegion, second: &MemoryRegion) -> bool {
    first.start() < second.end() && second.start() < first.end()
}
