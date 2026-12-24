// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Trains the memory of Erista.

#![no_std]
#![no_main]

#[path = "../common/machine.rs"]
mod machine;
#[path = "../common/training.rs"]
mod training;
#[path = "../common/variable.rs"]
mod variable;

use ams_fusee_mtc::erista::MemoryTraining;
use ams_fusee_program::training::Command;
use variable::Variable;

static TRAINING: Variable<MemoryTraining> = Variable::new(MemoryTraining::new());

/// The boot loader calls this with a [`Command`].
#[unsafe(no_mangle)]
#[unsafe(link_section = ".text.start")]
extern "C" fn _start(command: u32) -> u32 {
    if Command::from_number(command) != Some(Command::Train) {
        // The memory keeps its speed on this SoC.
        return 0;
    }
    // SAFETY: Only the boot loader calls this, once at a time.
    let training = unsafe { TRAINING.get() };
    // SAFETY: The boot loader has called this program.
    unsafe { training::run(|devices, dram_id| training.run(devices, dram_id).map(|_| ())) }
}
