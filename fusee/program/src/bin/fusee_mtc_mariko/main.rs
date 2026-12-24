// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Trains the memory of Mariko.

#![no_std]
#![no_main]

#[path = "../common/machine.rs"]
mod machine;
#[path = "../common/training.rs"]
mod training;
#[path = "../common/variable.rs"]
mod variable;

use ams_fusee_mtc::mariko::MemoryTraining;
use ams_fusee_program::training::Command;
use variable::Variable;

/// The boot loader keeps this with the rest of the program until it needs it
/// again.
static TRAINING: Variable<MemoryTraining> = Variable::new(MemoryTraining::new());

/// The boot loader calls this with a [`Command`].
#[unsafe(no_mangle)]
#[unsafe(link_section = ".text.start")]
extern "C" fn _start(command: u32) -> u32 {
    let Some(command) = Command::from_number(command) else {
        return 0;
    };
    // SAFETY: Only the boot loader calls this, once at a time.
    let training = unsafe { TRAINING.get() };
    // SAFETY: The boot loader has called this program.
    unsafe {
        training::run(|devices, dram_id| match command {
            Command::Train => training.run(devices, dram_id).map(|_| ()),
            Command::RestoreClockRate => training.restore_clock_rate(devices),
        })
    }
}
