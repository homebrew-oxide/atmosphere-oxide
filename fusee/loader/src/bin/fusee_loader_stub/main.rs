// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Uncompresses the boot loader and starts it.

#![no_std]
#![no_main]

use core::arch::{asm, global_asm};
use core::panic::PanicInfo;
use core::{ptr, slice};

use ams_fusee_loader::uncompress;
use ams_reg::{Mmio, Registers};
use ams_tegra::State;
use ams_tegra::flow_ctlr::{self as flow, FlowCtlr, HaltCopEventsMode};

/// The memory for the boot loader. The upper end is only free until it starts.
const PROGRAM_START: usize = 0x4000_1000;
const PROGRAM_END: usize = 0x4003_D000;
/// The size of the boot loader. Only zeros come after it.
const PROGRAM_SIZE: usize = 0x2_B000;

#[used]
#[unsafe(link_section = ".payload")]
static PAYLOAD: [u8; PAYLOAD_SIZE] = *include_bytes!(concat!(env!("OUT_DIR"), "/program.lz4"));
const PAYLOAD_SIZE: usize = include_bytes!(concat!(env!("OUT_DIR"), "/program.lz4")).len();

// This program can be anywhere when it starts. It first moves its start, goes on
// there and moves the rest. Then it copies the Rust code out of the way.
global_asm!(
    ".section .start, \"ax\"",
    ".arm",
    ".global _start",
    ".type _start, %function",
    "_start:",
    "msr cpsr_fsxc, #0xDF",
    "ldr r0, =_start",
    "adr r1, _start",
    "ldr r2, =__image_size",
    "cmp r0, r1",
    "beq 3f",
    "mov r3, #0x100",
    "0:",
    "ldmia r1!, {{r4-r11}}",
    "stmia r0!, {{r4-r11}}",
    "subs r3, r3, #32",
    "bne 0b",
    "ldr r3, =1f",
    "bx r3",
    "1:",
    "sub r2, r2, #0x100",
    "2:",
    "ldmia r1!, {{r4-r11}}",
    "stmia r0!, {{r4-r11}}",
    "subs r2, r2, #32",
    "bgt 2b",
    "3:",
    "ldr r0, =__stub_start",
    "ldr r1, =__stub_load",
    "ldr r2, =__stub_end",
    "4:",
    "ldmia r1!, {{r4-r11}}",
    "stmia r0!, {{r4-r11}}",
    "cmp r0, r2",
    "blo 4b",
    "ldr sp, ={stack}",
    "ldr r0, ={start_program}",
    "bx r0",
    ".ltorg",
    stack = const PROGRAM_START,
    start_program = sym start_program,
);

#[doc(alias = "UncompressAndExecute")]
extern "C" fn start_program() -> ! {
    let memory = ptr::with_exposed_provenance_mut(PROGRAM_START);
    // SAFETY: This code and its stack are not in this part of the memory. What
    // was there is not used any more, except for the payload, which only this
    // slice accesses.
    let memory = unsafe { slice::from_raw_parts_mut(memory, PROGRAM_END - PROGRAM_START) };
    let payload = (&raw const PAYLOAD).addr() - PROGRAM_START;
    memory.copy_within(payload..payload + PAYLOAD_SIZE, memory.len() - PAYLOAD_SIZE);
    if uncompress(memory, PAYLOAD_SIZE, PROGRAM_SIZE).is_none() {
        halt();
    }
    // SAFETY: The boot loader is there now, and its first instruction is an ARM
    // instruction.
    let program: extern "C" fn() -> ! =
        unsafe { core::mem::transmute(ptr::with_exposed_provenance::<()>(PROGRAM_START)) };
    program()
}

#[doc(alias = "ErrorStop")]
fn halt() -> ! {
    // SAFETY: These are the registers for the flow of the processors. Nothing
    // else uses them.
    let registers: Mmio<FlowCtlr> = unsafe { Mmio::new(0x6000_7000) };
    loop {
        registers.write_fields(
            flow::HALT_COP_EVENTS,
            flow::HALT_COP_EVENTS_MODE.value(HaltCopEventsMode::FlowModeStop)
                | flow::HALT_COP_EVENTS_JTAG.value(State::Enabled),
        );
    }
}

/// Only builds without `build-fusee` get here. In the others, the compiler
/// writes the instruction in place of the call.
#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    // SAFETY: This is an undefined instruction, so the program ends.
    unsafe { asm!(".inst.n 0xDEFE", options(noreturn)) }
}
