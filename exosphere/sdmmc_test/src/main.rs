// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The start of the test on the boot processor.

#![no_std]
#![no_main]

#[path = "../../../fusee/program/src/bin/common/machine.rs"]
mod machine;

use core::arch::global_asm;
use core::panic::PanicInfo;
use core::ptr;

use ams_exo_boot::layout::{
    PHYSICAL_DEVICE_APB_MISC, PHYSICAL_DEVICE_EXCEPTION_VECTORS, PHYSICAL_DEVICE_PMC,
};
use ams_exo_soc::fuse::Fuses;
use ams_fusee_program::hardware::StorageDevices;
use ams_fusee_program::platform::{FUSES, Platform};
use ams_fusee_program::sd_card::setup_pads;
use ams_reg::{Mmio, Registers};
use ams_sdmmc::{Controller, Instance, SD_CARD_WORK_BUFFER_SIZE, SECTOR_SIZE, SdCard};
use ams_tegra::Switch;
use ams_tegra::evp::{self, Evp};
use ams_tegra::pmc::{self, Pmc};
use exosphere_sdmmc_test::{Report, SECTOR_COUNT, test_card};

use machine::Machine;

/// Where the first sectors and the result are after the test.
const SECTORS: usize = 0x4003_8000;
const REPORT: usize = 0x4003_C000;

global_asm!(
    ".section .text.start, \"ax\"",
    ".arm",
    ".global _start",
    "_start:",
    "msr cpsr_cxsf, #0xDF",
    "ldr sp, =0x40031000",
    "ldr r0, =2f",
    "ldr r1, ={main}",
    "bx r1",
    // Each mode of the processor has its own stack pointer.
    "2: ldr sp, =0x40031000",
    "ldr r0, ={reset}",
    "bx r0",
    ".ltorg",
    main = sym main,
    reset = sym reset,
);

#[repr(align(8))]
struct WorkBuffer([u8; SD_CARD_WORK_BUFFER_SIZE]);

extern "C" fn main(exception_handler: u32) -> ! {
    let vectors = PHYSICAL_DEVICE_EXCEPTION_VECTORS.start() as usize;
    // SAFETY: The program is the only user of all devices.
    let vectors = unsafe { Mmio::<Evp>::new(vectors) };
    for vector in 1..8 {
        vectors.write(evp::COP_RESET_VECTOR.add(vector * 4), exception_handler);
    }

    // SAFETY: As above.
    let pinmux = unsafe { Mmio::new(PHYSICAL_DEVICE_APB_MISC.start() as usize) };
    setup_pads(&pinmux);
    // SAFETY: As above.
    let machine = unsafe { Machine::new() };
    let fuses = Fuses::new(machine.registers(FUSES));

    let sectors = ptr::with_exposed_provenance_mut::<[u8; SECTOR_COUNT * SECTOR_SIZE]>(SECTORS);
    // SAFETY: The memory is free. It is after the program and its stack.
    let sectors = unsafe { &mut *sectors };
    // SAFETY: As above. Any value is valid.
    let report = unsafe { Mmio::<Report>::new(REPORT) };

    let devices = StorageDevices::new(machine, fuses.soc_type());
    let mut work_buffer = WorkBuffer([0; _]);
    let controller = Controller::new(Instance::Sdmmc1, devices);
    let mut card = SdCard::new(controller, &mut work_buffer.0, None);
    test_card(&mut card, sectors, &report);
    reset()
}

#[doc(alias = "PmcMainReboot")]
#[doc(alias = "ExceptionHandler")]
extern "C" fn reset() -> ! {
    // SAFETY: The rest of the program does not run any more.
    let power = unsafe { Mmio::<Pmc>::new(PHYSICAL_DEVICE_PMC.start() as usize) };
    power.write_fields(pmc::CNTRL, pmc::CNTRL_MAIN_RESET.value(Switch::Enable));
    loop {
        core::hint::spin_loop();
    }
}

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    reset()
}
