// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The start of the program, at EL3 and in the address space of the secure
//! monitor.

#![no_std]
#![no_main]

use core::arch::{asm, global_asm};
use core::panic::PanicInfo;
use core::ptr;

use ams_common::FatalErrorContext;
use ams_dd::{CpuCache, DataCache};
use ams_display::{FrameBuffer, PIXEL_COUNT};
use ams_exo_boot::ConfigurationContext;
use ams_exo_boot::layout::*;
use ams_exo_soc::SystemTimer;
use ams_reg::{Block, Mmio};
use ams_tegra::timer;
use ams_util::Timer;
use exosphere_mariko_fatal::device_page_table::{DeviceMemory, Table};
use exosphere_mariko_fatal::platform::{Location, Platform};
use exosphere_mariko_fatal::{CardMemory, DisplayMemory, restart, run};

const PAGE_SIZE: usize = 0x1000;

global_asm!(
    ".section .text.start, \"ax\"",
    ".global _start",
    "_start:",
    "ldr x20, ={stack}",
    "mov sp, x20",
    "adrp x0, __bss_start",
    "add x0, x0, :lo12:__bss_start",
    "adrp x1, __bss_end",
    "add x1, x1, :lo12:__bss_end",
    "2:",
    "cmp x0, x1",
    "b.hs 3f",
    "stp xzr, xzr, [x0], #16",
    "b 2b",
    "3:",
    "b {main}",
    ".ltorg",
    stack = const VIRTUAL_TZRAM_MARIKO_PROGRAM_STACK.end(),
    main = sym main,
);

static TIMER: SystemTimer<Mmio<timer::Timer>> =
    // SAFETY: The monitor has mapped the timer, and this only reads the counter.
    SystemTimer::new(unsafe { Mmio::new(VIRTUAL_DEVICE_TIMER.start() as usize) });

/// The address space of the monitor, which does not run any more.
#[derive(Clone, Copy)]
struct Processor;

impl Platform for Processor {
    type Io<B: Block> = Mmio<B>;

    fn registers<B: Block>(&self, location: Location<B>) -> Mmio<B> {
        let block = MemoryRegion::new(location.address(), B::SIZE as u64);
        let device = DEVICES
            .iter()
            .find(|device| device.physical.contains(&block))
            .expect("the monitor has mapped the device");
        let offset = block.start() - device.physical.start();
        // SAFETY: The registers of `B` are there. Drivers of this program that
        // share a block run one after the other.
        unsafe { Mmio::new((device.virtual_start + offset) as usize) }
    }
}

impl Timer for Processor {
    fn now_us(&self) -> u32 {
        TIMER.now_us()
    }
}

impl DataCache for Processor {
    fn store(&self, buffer: &[u8]) {
        CpuCache.store(buffer);
    }

    fn flush(&self, buffer: &[u8]) {
        CpuCache.flush(buffer);
    }

    fn invalidate(&self, buffer: &mut [u8]) {
        CpuCache.invalidate(buffer);
    }
}

/// Returns a pointer to the start of a region.
fn pointer<T>(region: MemoryRegion) -> *mut T {
    assert!(size_of::<T>() as u64 <= region.size());
    ptr::with_exposed_provenance_mut(region.start() as usize)
}

/// # Safety
///
/// The regions must be the same mapped memory. The caller must be the first to
/// use it.
unsafe fn table(memory: MemoryRegion, physical: MemoryRegion) -> Table {
    // SAFETY: The caller promises this, and any content is valid.
    let entries = unsafe { &mut *pointer(memory) };
    // SAFETY: As above.
    unsafe { Table::new(entries, physical.start()) }
}

/// # Safety
///
/// This must be the first and only call.
unsafe fn card_memory() -> CardMemory {
    const DATA: MemoryRegion = VIRTUAL_DRAM_SDMMC_MAPPED_DATA;
    let data = pointer::<[u8; DATA.size() as usize]>(DATA);
    // SAFETY: The monitor uses this memory only for sleep. All other cores have
    // stopped, and the caller promises that nobody else has a reference.
    let data = unsafe { &mut *data };
    let (transfer_buffer, work_buffer) = data.split_at_mut(DATA.size() as usize - PAGE_SIZE);
    CardMemory {
        // SAFETY: As above.
        directory: unsafe {
            table(
                VIRTUAL_DRAM_SDMMC1_L0_DEVICE_PAGE_TABLE,
                PHYSICAL_DRAM_SDMMC1_L0_DEVICE_PAGE_TABLE,
            )
        },
        // SAFETY: As above.
        table: unsafe {
            table(
                VIRTUAL_DRAM_SDMMC1_L1_DEVICE_PAGE_TABLE,
                PHYSICAL_DRAM_SDMMC1_L1_DEVICE_PAGE_TABLE,
            )
        },
        // SAFETY: The memory has only the two buffers.
        buffers: unsafe {
            DeviceMemory::new(
                DATA.start(),
                PHYSICAL_DRAM_SDMMC_MAPPED_DATA.start(),
                DATA.size(),
            )
        },
        transfer_buffer,
        work_buffer,
    }
}

/// # Safety
///
/// This must be the first and only call.
unsafe fn display_memory() -> DisplayMemory {
    const BUFFER: MemoryRegion = DRAM_DC_FRAMEBUFFER;
    // SAFETY: The monitor has mapped the memory for this program. It belonged to
    // the system, but its cores have stopped.
    let pixels = unsafe { &mut *pointer::<[u32; PIXEL_COUNT]>(BUFFER) };
    DisplayMemory {
        // SAFETY: As for the card.
        directory: unsafe {
            table(
                VIRTUAL_DRAM_DC_L0_DEVICE_PAGE_TABLE,
                PHYSICAL_DRAM_DC_L0_DEVICE_PAGE_TABLE,
            )
        },
        // SAFETY: There is only the frame buffer.
        buffer: unsafe { DeviceMemory::new(BUFFER.start(), BUFFER.start(), BUFFER.size()) },
        // SAFETY: The device memory above has the same addresses.
        frame_buffer: unsafe { FrameBuffer::new(pixels, BUFFER.start() as u32) },
    }
}

extern "C" fn main() -> ! {
    let configuration = pointer::<ConfigurationContext>(VIRTUAL_TZRAM_CONFIGURATION_DATA);
    // SAFETY: The monitor has set it up and does not run any more.
    let configuration = unsafe { &(*configuration).secmon };
    let report = pointer::<FatalErrorContext>(VIRTUAL_TZRAM_MARIKO_PROGRAM_FATAL_ERROR_CONTEXT);
    // SAFETY: The monitor has copied the report there. The image ends before it.
    let report = unsafe { &*report };
    // SAFETY: The program starts only once.
    let card = unsafe { card_memory() };
    // SAFETY: As above.
    let display = unsafe { display_memory() };
    run(&Processor, configuration, report, card, display);
    restart(&Processor)
}

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    // SAFETY: The monitor handles the exception. It restarts the console.
    unsafe { asm!("brk #1", options(noreturn)) }
}
