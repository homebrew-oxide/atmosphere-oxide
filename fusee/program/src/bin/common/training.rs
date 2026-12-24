// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the programs that train the memory have in common.

use core::arch::asm;
use core::panic::PanicInfo;

use ams_exo_soc::fuse::{DramId, Fuses};
use ams_fusee_mtc::Error;
use ams_fusee_program::hardware::TrainingDevices;
use ams_fusee_program::platform::{FUSES, Platform};
use ams_fusee_program::training::to_status;

use crate::machine::Machine;

/// Calls the function with what it needs, and returns a number for the boot
/// loader.
///
/// # Safety
///
/// The boot loader must have called this program.
pub unsafe fn run(
    train: impl FnOnce(&TrainingDevices<Machine>, DramId) -> Result<(), Error>,
) -> u32 {
    // SAFETY: The boot loader waits for this program.
    let machine = unsafe { Machine::new() };
    let fuses = Fuses::new(machine.registers(FUSES));
    to_status(train(&TrainingDevices::new(&machine), fuses.dram_id()))
}

/// Only builds without `build-fusee` get here. In the others, the compiler
/// writes the instruction in place of the call.
#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    // SAFETY: The exception goes to the boot loader.
    unsafe { asm!(".inst.n 0xDEFE", options(noreturn)) }
}
