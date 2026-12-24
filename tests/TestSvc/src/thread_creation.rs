// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::sync::atomic::AtomicU64;
use core::sync::atomic::Ordering::SeqCst;

use ams_svc::WAIT_INFINITE;
use ams_svc_user::{start_thread, wait_synchronization};
use ams_test_harness::{case, check};

use crate::util::{
    HIGHEST_TEST_PRIORITY, NUM_CORES, PAGE_SIZE, ScopedHeap, close, create_thread, raw,
};

static REGISTERS: [AtomicU64; 32] = [const { AtomicU64::new(0) }; 32];

/// Writes the registers that a new thread starts with to the 32 words at `x0`, and ends the thread.
#[allow(unsafe_code)]
#[unsafe(naked)]
extern "C-unwind" fn save_registers(_context: usize) -> ! {
    core::arch::naked_asm!(
        "stp  x0,  x1, [x0, #0x00]",
        "stp  x2,  x3, [x0, #0x10]",
        "stp  x4,  x5, [x0, #0x20]",
        "stp  x6,  x7, [x0, #0x30]",
        "stp  x8,  x9, [x0, #0x40]",
        "stp x10, x11, [x0, #0x50]",
        "stp x12, x13, [x0, #0x60]",
        "stp x14, x15, [x0, #0x70]",
        "stp x16, x17, [x0, #0x80]",
        "stp x18, x19, [x0, #0x90]",
        "stp x20, x21, [x0, #0xA0]",
        "stp x22, x23, [x0, #0xB0]",
        "stp x24, x25, [x0, #0xC0]",
        "stp x26, x27, [x0, #0xD0]",
        "stp x28, x29, [x0, #0xE0]",
        "mov x1, sp",
        "stp x30, x1, [x0, #0xF0]",
        "svc 0xA",
    )
}

fn fixed_register_contents() {
    let heap = ScopedHeap::new(PAGE_SIZE);
    REGISTERS
        .iter()
        .for_each(|register| register.store(0xCCCC_CCCC_CCCC_CCCC, SeqCst));
    let context = REGISTERS.as_ptr().expose_provenance();
    let stack_top = heap.address() + PAGE_SIZE;

    let thread = create_thread(
        save_registers,
        context,
        stack_top,
        HIGHEST_TEST_PRIORITY,
        NUM_CORES - 1,
    );
    check!(start_thread(raw(&thread)).is_ok());
    check!(wait_synchronization(&[raw(&thread)], WAIT_INFINITE).is_ok());
    check!(close(thread));

    for (i, register) in REGISTERS.iter().enumerate() {
        let value = register.load(SeqCst);
        match i {
            // The argument.
            0 => check!(value == context as u64),
            // An odd value for control flow integrity.
            18 => {
                check!(value != 0);
                check!(value & 1 != 0)
            }
            // The stack pointer.
            31 => check!(value == stack_top as u64),
            _ => check!(value == 0),
        };
    }
}

pub fn run() {
    case(
        "Creating a thread results in fixed register contents.",
        fixed_register_contents,
    );
}
