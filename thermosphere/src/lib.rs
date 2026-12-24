// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the hypervisor stub says about an exception.

#![no_std]
#![forbid(unsafe_code)]

use core::fmt::{self, Write};

/// The exception class of `hvc` from AArch64.
const EC_HVC64: u64 = 0x16;

/// The registers that the exception vectors save on the stack.
#[doc(alias = "guest_state")]
#[derive(Debug, Default)]
#[repr(C)]
pub struct GuestState {
    pub pc: u64,
    pub cpsr: u64,
    pub elr_el1: u64,
    pub spsr_el1: u64,
    pub sp_el0: u64,
    pub sp_el1: u64,
    pub esr_el2: u64,
    pub x: [u64; 31],
}

/// A value like `%p` of `printk`.
struct Pointer(u64);

impl fmt::Display for Pointer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            0 => write!(f, "{:>16}", "(null)"),
            value => write!(f, "{value:016x}"),
        }
    }
}

fn print_registers(out: &mut impl Write, state: &GuestState) -> fmt::Result {
    for (index, pair) in state.x[..30].as_chunks::<2>().0.iter().enumerate() {
        let number = index * 2;
        write!(out, "x{}:\t0x{}\t", number, Pointer(pair[0]))?;
        writeln!(out, "x{}:\t0x{}", number + 1, Pointer(pair[1]))?;
    }
    writeln!(out, "x30:\t0x{}", Pointer(state.x[30]))?;

    writeln!(
        out,
        "pc:\t0x{}\tcpsr:\t0x{}",
        Pointer(state.pc),
        Pointer(state.cpsr)
    )?;
    writeln!(
        out,
        "sp_el1:\t0x{}\tsp_el0:\t0x{}",
        Pointer(state.sp_el1),
        Pointer(state.sp_el0)
    )?;
    writeln!(
        out,
        "elr_el1:0x{}\tspsr_el1:0x{}",
        Pointer(state.elr_el1),
        Pointer(state.spsr_el1)
    )
}

/// Reports a vector that the stub does not expect.
pub fn unhandled_vector(out: &mut impl Write, state: &GuestState) -> fmt::Result {
    out.write_str("\nAn unexpected vector happened!\n")?;
    print_registers(out, state)?;
    out.write_str("\n\n")
}

/// Handles a synchronous exception from a lower level. Only `hvc` is expected.
pub fn handle_hypercall(out: &mut impl Write, state: &GuestState) -> fmt::Result {
    if (state.esr_el2 >> 26) & 0x3F == EC_HVC64 {
        out.write_str("Got a HVC call from 64-bit code.\n")?;
        write!(
            out,
            "Calling instruction was: hvc {}\n\n",
            state.esr_el2 & 0xFFFF
        )?;
        out.write_str("Calling context (you can use these regs as hypercall args!):\n")?;
    } else {
        writeln!(
            out,
            "Unexpected hypercall! ESR={}",
            Pointer(state.esr_el2 & 0xFFFF_FFFF)
        )?;
    }
    print_registers(out, state)?;
    out.write_str("\n\n")
}

#[cfg(test)]
mod tests {
    extern crate std;

    use std::string::String;

    use super::*;

    #[test]
    fn hypercall_report() {
        let mut state = GuestState {
            esr_el2: EC_HVC64 << 26 | 1 << 25 | 7,
            ..GuestState::default()
        };
        state.x[1] = 0xABC;

        let mut out = String::new();
        handle_hypercall(&mut out, &state).unwrap();

        assert!(out.starts_with(
            "Got a HVC call from 64-bit code.\nCalling instruction was: hvc 7\n\n\
             Calling context (you can use these regs as hypercall args!):\n\
             x0:\t0x          (null)\tx1:\t0x0000000000000abc\n"
        ));
        assert!(out.ends_with("elr_el1:0x          (null)\tspsr_el1:0x          (null)\n\n\n"));
    }
}
