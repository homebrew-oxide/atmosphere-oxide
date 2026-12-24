// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The start of the program, the handlers for exceptions and the reboot.

use core::arch::{global_asm, naked_asm};

use ams_exo_boot::layout::PHYSICAL_DEVICE_PMC;
use ams_fusee_core::package3::Package3;
use ams_fusee_program::fatal::{REBOOT_PAYLOAD, REBOOT_STUB};
use ams_reg::Registers;
use ams_tegra::evp::{self, Evp};
use ams_tegra::pmc;

/// The boot needs about 14 KiB of stack. Below it, there is only the start code,
/// which is done by then.
const STACK_TOP: u32 = 0x4000_9000;

const PMC_CNTRL: usize = PHYSICAL_DEVICE_PMC.start() as usize + pmc::CNTRL.offset();
const PMC_CNTRL_MAIN_RESET: u32 = pmc::CNTRL_MAIN_RESET.mask();

const REBOOT_STUB_SIZE: usize = Package3::REBOOT_STUB.end - Package3::REBOOT_STUB.start;
const REBOOT_PAYLOAD_SIZE: usize = Package3::FUSEE.end - Package3::FUSEE.start;

// The boot ROM and the loader start this in ARM state, and the vectors lead to
// the handlers in ARM state too.
global_asm!(
    ".section .start, \"ax\"",
    ".arm",
    ".global _start",
    ".type _start, %function",
    "_start:",
    // Supervisor mode without interrupts.
    "msr cpsr_fsxc, #0xD3",
    "ldr sp, ={stack}",
    "ldr r0, ={main}",
    "bx r0",
    ".ltorg",

    ".section .text.exceptions, \"ax\"",
    ".arm",
    ".global exception_handlers",
    ".type exception_handlers, %function",
    "exception_handlers:",
    ".irp number, 0, 1, 2, 3, 4, 5, 6, 7",
    "mov r0, #\\number",
    "b 0f",
    ".endr",
    "0:",
    "mov r1, lr",
    // A supervisor call has another return address.
    "msr cpsr_c, #0xD3",
    "mov r2, lr",
    "msr cpsr_c, #0xD7",
    // The interrupted code never goes on, so its stack is free.
    "ldr sp, ={stack}",
    "ldr r3, ={report}",
    "bx r3",
    ".ltorg",
    stack = const STACK_TOP,
    main = sym crate::main,
    report = sym crate::report_exception,
);

unsafe extern "C" {
    /// One handler of 8 bytes for each vector.
    #[link_name = "exception_handlers"]
    safe static HANDLERS: [[u32; 2]; 8];
}

#[doc(alias = "SetExceptionVector")]
pub fn install_exception_handlers(vectors: &impl Registers<Evp>) {
    let registers = [
        evp::COP_RESET_VECTOR,
        evp::COP_UNDEF_VECTOR,
        evp::COP_SWI_VECTOR,
        evp::COP_PREFETCH_ABORT_VECTOR,
        evp::COP_DATA_ABORT_VECTOR,
        evp::COP_RSVD_VECTOR,
        evp::COP_IRQ_VECTOR,
        evp::COP_FIQ_VECTOR,
    ];
    for (register, handler) in registers.into_iter().zip(&HANDLERS) {
        vectors.write(register, (&raw const *handler).expose_provenance() as u32);
    }
}

/// Copies two programs to where they run and resets the console. The second one
/// overwrites most of this program, and maybe the stack, so this uses neither.
///
/// # Safety
///
/// Both programs must be readable. The registers for the reboot must be ready.
#[instruction_set(arm::a32)]
#[unsafe(naked)]
#[unsafe(link_section = ".text.reboot")]
pub unsafe extern "C" fn reboot(
    stub: *const [u8; REBOOT_STUB_SIZE],
    payload: *const [u8; REBOOT_PAYLOAD_SIZE],
) -> ! {
    naked_asm!(
        "ldr r2, ={stub}",
        "mov r3, #{stub_size}",
        "0:",
        "ldmia r0!, {{r4-r11}}",
        "stmia r2!, {{r4-r11}}",
        "subs r3, r3, #32",
        "bne 0b",
        "ldr r2, ={payload}",
        "mov r3, #{payload_size}",
        "1:",
        "ldmia r1!, {{r4-r11}}",
        "stmia r2!, {{r4-r11}}",
        "subs r3, r3, #32",
        "bne 1b",
        "ldr r0, ={control}",
        "mov r1, #{main_reset}",
        "str r1, [r0]",
        "2:",
        "b 2b",
        ".ltorg",
        stub = const REBOOT_STUB,
        stub_size = const REBOOT_STUB_SIZE,
        payload = const REBOOT_PAYLOAD,
        payload_size = const REBOOT_PAYLOAD_SIZE,
        control = const PMC_CNTRL,
        main_reset = const PMC_CNTRL_MAIN_RESET,
    )
}
