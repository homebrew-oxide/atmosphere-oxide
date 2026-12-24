// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Where `printk` writes to.

/// The PL011 of the "virt" board of QEMU.
#[cfg(feature = "qemu-virt")]
#[allow(unsafe_code)]
pub fn write(bytes: &[u8]) {
    const DATA: *mut u32 = 0x0900_0000 as *mut u32;
    const FLAGS: *const u32 = 0x0900_0018 as *const u32;
    const TRANSMIT_FULL: u32 = 1 << 5;

    for &byte in bytes {
        // SAFETY: The board has the flag register at this address.
        while unsafe { FLAGS.read_volatile() } & TRANSMIT_FULL != 0 {
            core::hint::spin_loop();
        }
        // SAFETY: The board has the data register at this address.
        unsafe { DATA.write_volatile(byte.into()) };
    }
}

/// The program has no driver for the UART of the console yet.
#[cfg(not(feature = "qemu-virt"))]
pub fn write(_bytes: &[u8]) {}
