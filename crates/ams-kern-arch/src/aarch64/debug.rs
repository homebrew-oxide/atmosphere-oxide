// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Break points and single steps of the current core.
//!
//! They only stop processes, because the kernel never allows debug exceptions for
//! itself.

use core::arch::asm;

use super::registers::{read_register, write_register};

const SOFTWARE_STEP: u64 = 1 << 0;

/// The indices of the last registers of each kind.
#[doc(alias = "DebugFeatureRegisterAccessor")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LastRegisters {
    pub break_point: u32,
    pub watch_point: u32,
    /// One less than the number of break points at the end that can compare the
    /// process.
    pub context_aware: u32,
}

pub fn last_registers() -> LastRegisters {
    let features = read_register!(id_aa64dfr0_el1);
    let field = |shift: u32| (features >> shift & 0xF) as u32;
    LastRegisters {
        break_point: field(12),
        watch_point: field(20),
        context_aware: field(28),
    }
}

/// Defines functions that set and read a pair of registers.
macro_rules! register_pairs {
    ($(#[$meta:meta])* $name:ident $read:ident, $control:literal $value:literal, $($index:literal)+) => {
        $(#[$meta])*
        pub fn $name(index: u32, control: u64, value: u64) {
            match index {
                $($index => {
                    // SAFETY: Debug exceptions only happen in processes. The point is
                    // off while its value changes.
                    unsafe {
                        asm!(
                            concat!("msr ", $control, $index, "_el1, xzr"), "dsb sy", "isb",
                            concat!("msr ", $value, $index, "_el1, {value}"), "dsb sy", "isb",
                            concat!("msr ", $control, $index, "_el1, {control}"), "dsb sy", "isb",
                            control = in(reg) control,
                            value = in(reg) value,
                            options(nostack, preserves_flags),
                        );
                    }
                })+
                _ => panic!("the register does not exist"),
            }
        }

        /// Returns the control and the value of a register.
        pub(super) fn $read(index: u32) -> (u64, u64) {
            let (control, value);
            match index {
                $($index => {
                    // SAFETY: Reading the registers has no effect.
                    unsafe {
                        asm!(
                            concat!("mrs {}, ", $control, $index, "_el1"),
                            concat!("mrs {}, ", $value, $index, "_el1"),
                            out(reg) control,
                            out(reg) value,
                            options(nomem, nostack, preserves_flags),
                        );
                    }
                })+
                _ => panic!("the register does not exist"),
            }
            (control, value)
        }
    };
}

register_pairs! {
    /// Stops processes that execute an instruction.
    ///
    /// # Panics
    ///
    /// Panics if there never is such a register.
    set_break_point break_point, "dbgbcr" "dbgbvr", 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15
}
register_pairs! {
    /// Stops processes that access data.
    ///
    /// # Panics
    ///
    /// Panics if there never is such a register.
    set_watch_point watch_point, "dbgwcr" "dbgwvr", 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15
}

/// Sets whether a process stops after one instruction. This changes with the next
/// return to a process.
#[doc(alias = "SetSoftwareStep")]
pub fn set_single_step(is_enabled: bool) {
    let old = read_register!(mdscr_el1) & !SOFTWARE_STEP;
    let new = if is_enabled { old | SOFTWARE_STEP } else { old };
    // SAFETY: As above.
    unsafe { write_register!(mdscr_el1, new) };
}
