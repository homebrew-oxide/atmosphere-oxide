// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The first program of the main processor. It unpacks the secure monitor and
//! starts it.

#![no_std]
#![no_main]

use core::arch::global_asm;
use core::panic::PanicInfo;
use core::{mem, ptr, slice};

use ams_compression::lz4;
use ams_exo_boot::layout::{
    MemoryRegion, PHYSICAL_DEVICE_TIMER, PHYSICAL_IRAM_BOOT_CODE_IMAGE,
    PHYSICAL_TZRAM_FULL_PROGRAM_IMAGE,
};
use ams_exo_soc::{SystemTimer, Watchdog};
use ams_reg::Mmio;

global_asm!(
    ".section .text.start, \"ax\"",
    ".global _start",
    "_start:",
    "msr daifset, #0xF",
    "bl {prepare_core}",
    // The end of the TZRAM is still free.
    "ldr x20, =0x7C020000",
    "mov sp, x20",
    "b {start}",
    ".ltorg",
    prepare_core = sym ams_exo_arch::start::prepare_core,
    start = sym start,
);

// These are not constants of the program, because the monitor overwrites them.
global_asm!(
    ".section .boot_code, \"a\"",
    concat!(".incbin \"", env!("OUT_DIR"), "/boot_code.lz4\""),
    ".section .program, \"a\"",
    concat!(".incbin \"", env!("OUT_DIR"), "/program.lz4\""),
);

unsafe extern "C" {
    static __boot_code_start: u8;
    static __boot_code_end: u8;
    static __program_start: u8;
    static __program_end: u8;
}

#[doc(alias = "UncompressAndExecute")]
extern "C" fn start() -> ! {
    let program = (&raw const __program_start, &raw const __program_end);
    // SAFETY: The program is there until the boot code overwrites it. Nothing
    // uses the TZRAM yet, except for the stack behind the image.
    unsafe { unpack(PHYSICAL_TZRAM_FULL_PROGRAM_IMAGE, program) };
    let boot_code = (&raw const __boot_code_start, &raw const __boot_code_end);
    // SAFETY: The linker script checks that the boot code is before its
    // destination. Of this program, only the image that is in its place already
    // is behind it.
    unsafe { unpack(PHYSICAL_IRAM_BOOT_CODE_IMAGE, boot_code) };

    let entry = ptr::with_exposed_provenance::<()>(PHYSICAL_IRAM_BOOT_CODE_IMAGE.start() as usize);
    // SAFETY: The image starts with its first instruction.
    let entry = unsafe { mem::transmute::<*const (), extern "C" fn() -> !>(entry) };
    entry()
}

/// Decompresses the image between the two addresses.
///
/// # Safety
///
/// Nothing else may use the memory, and the image must not be in it.
#[doc(alias = "Uncompress")]
unsafe fn unpack(memory: MemoryRegion, (start, end): (*const u8, *const u8)) {
    let image = ptr::with_exposed_provenance(start.addr());
    // SAFETY: The linker script puts the image between the two symbols.
    let image = unsafe { slice::from_raw_parts(image, end.addr() - start.addr()) };
    let output = ptr::with_exposed_provenance_mut(memory.start() as usize);
    // SAFETY: The caller promises that the memory is free. All bytes are valid.
    let output = unsafe { slice::from_raw_parts_mut(output, memory.size() as usize) };
    if lz4::decompress(output, image).is_err() {
        reboot();
    }
}

#[doc(alias = "ErrorReboot")]
fn reboot() -> ! {
    // SAFETY: Nothing else of this program uses the timers.
    let timer = SystemTimer::new(unsafe { Mmio::new(PHYSICAL_DEVICE_TIMER.start() as usize) });
    timer.reboot(Watchdog::Cpu0)
}

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    reboot()
}
