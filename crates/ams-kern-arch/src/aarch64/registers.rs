// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Access to system registers.

/// Reads a system register. All registers that this is used for can be read at
/// any time without an effect.
macro_rules! read_register {
    ($name:ident) => {{
        let value: u64;
        // SAFETY: Reading the register has no effect.
        unsafe {
            core::arch::asm!(
                concat!("mrs {}, ", stringify!($name)),
                out(reg) value,
                options(nomem, nostack, preserves_flags),
            );
        }
        value
    }};
}

/// Writes a system register. This is unsafe, because it can change how the
/// processor runs the program.
macro_rules! write_register {
    ($name:ident, $value:expr) => {
        core::arch::asm!(
            concat!("msr ", stringify!($name), ", {}"),
            in(reg) $value,
            options(nostack, preserves_flags),
        )
    };
}

pub(super) use {read_register, write_register};
