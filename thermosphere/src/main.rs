// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The program starts at EL2, sets the exception vectors there, goes to EL1
//! and stops: a system to start is not there yet.
//!
//! The vectors save the registers as `GuestState` and report the exception.

#![no_std]
#![no_main]
#![deny(unsafe_code)]

mod port;

use core::arch::{asm, global_asm, naked_asm};
use core::fmt::{self, Write};
use core::panic::PanicInfo;

use thermosphere::GuestState;

#[allow(unsafe_code)]
mod start {
    use super::*;

    global_asm!(
        r#"
        .pushsection .text.start, "ax"
        .global _start
    _start:
        ldr     x1, =el2_stack_end
        mov     sp, x1

        ldr     x1, =lds_bss_start
        ldr     x2, =lds_bss_end
    4:  cmp     x1, x2
        b.hs    5f
        str     xzr, [x1], #8
        b       4b
    5:  b       {main}
        .popsection

        .macro  ventry label
        .balign 0x80
        b       \label
        .endm

        .pushsection .text.vectors, "ax"
        .balign 0x800
        .global el2_vector_table
    el2_vector_table:
        // EL2 with SP_EL0
        ventry  2f
        ventry  2f
        ventry  2f
        ventry  2f
        // EL2 with SP_EL2
        ventry  2f
        ventry  2f
        ventry  2f
        ventry  2f
        // 64-bit EL0 and EL1
        ventry  3f
        ventry  2f
        ventry  2f
        ventry  2f
        // 32-bit EL0 and EL1
        ventry  2f
        ventry  2f
        ventry  2f
        ventry  2f

        // Pushes a GuestState.
        .macro  save_registers
        stp     x29, x30, [sp, #-16]!
        stp     x27, x28, [sp, #-16]!
        stp     x25, x26, [sp, #-16]!
        stp     x23, x24, [sp, #-16]!
        stp     x21, x22, [sp, #-16]!
        stp     x19, x20, [sp, #-16]!
        stp     x17, x18, [sp, #-16]!
        stp     x15, x16, [sp, #-16]!
        stp     x13, x14, [sp, #-16]!
        stp     x11, x12, [sp, #-16]!
        stp     x9,  x10, [sp, #-16]!
        stp     x7,  x8,  [sp, #-16]!
        stp     x5,  x6,  [sp, #-16]!
        stp     x3,  x4,  [sp, #-16]!
        stp     x1,  x2,  [sp, #-16]!
        mrs     x20, esr_el2
        stp     x20, x0,  [sp, #-16]!
        mrs     x0, sp_el0
        mrs     x1, sp_el1
        stp     x0,  x1,  [sp, #-16]!
        mrs     x0, elr_el1
        mrs     x1, spsr_el1
        stp     x0,  x1,  [sp, #-16]!
        mrs     x0, elr_el2
        mrs     x1, spsr_el2
        stp     x0,  x1,  [sp, #-16]!
        .endm

        .macro  restore_registers
        ldp     x0,  x1,  [sp], #16
        msr     elr_el2, x0
        msr     spsr_el2, x1
        ldp     x0,  x1,  [sp], #16
        msr     elr_el1, x0
        msr     spsr_el1, x1
        ldp     x0,  x1,  [sp], #16
        msr     sp_el0, x0
        msr     sp_el1, x1
        ldp     x20, x0,  [sp], #16
        ldp     x1,  x2,  [sp], #16
        ldp     x3,  x4,  [sp], #16
        ldp     x5,  x6,  [sp], #16
        ldp     x7,  x8,  [sp], #16
        ldp     x9,  x10, [sp], #16
        ldp     x11, x12, [sp], #16
        ldp     x13, x14, [sp], #16
        ldp     x15, x16, [sp], #16
        ldp     x17, x18, [sp], #16
        ldp     x19, x20, [sp], #16
        ldp     x21, x22, [sp], #16
        ldp     x23, x24, [sp], #16
        ldp     x25, x26, [sp], #16
        ldp     x27, x28, [sp], #16
        ldp     x29, x30, [sp], #16
        .endm

    2:  save_registers
        mov     x0, sp
        bl      {unhandled_vector}
        restore_registers
        eret

    3:  save_registers
        mov     x0, sp
        bl      {handle_hypercall}
        restore_registers
        eret

        .purgem ventry
        .purgem save_registers
        .purgem restore_registers
        .popsection
    "#,
        main = sym main,
        unhandled_vector = sym unhandled_vector,
        handle_hypercall = sym handle_hypercall,
    );

    /// Goes to EL1 with a new stack and calls `main_el1` there.
    #[unsafe(naked)]
    pub extern "C" fn switch_to_el1() -> ! {
        naked_asm!(
            "adr     x2, 6f",
            "msr     elr_el2, x2",
            // EL1 with SP_EL1; D, A, I and F masked.
            "mov     x2, #0x3c5",
            "msr     spsr_el2, x2",
            // The stack of EL2 is empty for the next exception.
            "ldr     x2, =el2_stack_end",
            "mov     sp, x2",
            "eret",
            "6:",
            "ldr     x2, =el1_stack_end",
            "mov     sp, x2",
            "b       {main_el1}",
            main_el1 = sym main_el1,
        )
    }

    pub fn current_el() -> u64 {
        let value: u64;
        // SAFETY: Reading CurrentEL changes nothing and is allowed at EL1 and EL2.
        unsafe { asm!("mrs {}, CurrentEL", out(reg) value, options(nomem, nostack)) };
        value >> 2
    }

    /// Must be called at EL2.
    pub fn set_vectors() {
        // SAFETY: The table above handles every exception and returns with all
        // registers as before. Below EL2 the instruction traps.
        unsafe {
            asm!(
                "adr {table}, el2_vector_table",
                "msr vbar_el2, {table}",
                table = out(reg) _,
                options(nomem, nostack),
            )
        };
        // The firmware of a console leaves EL1 in AArch64 state. QEMU does not.
        #[cfg(feature = "qemu-virt")]
        // SAFETY: HCR_EL2.RW only selects the state of EL1, where no code runs yet.
        unsafe {
            asm!("msr hcr_el2, {}", in(reg) 1u64 << 31, options(nomem, nostack))
        };
    }
}

/// The serial console.
struct Console;

impl Write for Console {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        port::write(text.as_bytes());
        Ok(())
    }
}

/// Prints the report about an error and stops.
fn panic_with(message: impl FnOnce()) -> ! {
    const LINE: &str = "-----------------------------------------------------------------";
    // Writing to the console cannot fail.
    let _ = write!(Console, "\n\n{LINE}\nPANIC: ");
    message();
    let _ = write!(Console, "\n{LINE}\n");
    halt()
}

fn halt() -> ! {
    loop {
        core::hint::spin_loop();
    }
}

/// Prints "Thermosphère" between two texts, with the `è` as one byte of Latin-1.
fn print_name(before: &str, after: &str) {
    port::write(before.as_bytes());
    port::write(b"Thermosph\xE8re");
    port::write(after.as_bytes());
}

extern "C" fn main() -> ! {
    let el = start::current_el();
    port::write(b"Welcome to Atmosph\xE8re");
    print_name(" ", "!\n");
    let _ = writeln!(Console, "Running at EL{el}.");

    if el != 2 {
        panic_with(|| print_name("", " must be launched from EL2!"));
    }

    start::set_vectors();

    let _ = Console.write_str("\nSwitching to EL1...\n");
    start::switch_to_el1()
}

extern "C" fn main_el1() -> ! {
    let el = start::current_el();
    let _ = writeln!(Console, "Now executing from EL{el}!");
    if el != 1 {
        panic_with(|| port::write(b"Executing with more privilege than we expect!"));
    }
    panic_with(|| port::write(b"We should launch Horizon here!"))
}

extern "C" fn unhandled_vector(state: &GuestState) {
    let _ = thermosphere::unhandled_vector(&mut Console, state);
}

extern "C" fn handle_hypercall(state: &GuestState) {
    let _ = thermosphere::handle_hypercall(&mut Console, state);
}

#[panic_handler]
fn panic(info: &PanicInfo<'_>) -> ! {
    panic_with(|| {
        let _ = write!(Console, "{}", info.message());
    })
}
