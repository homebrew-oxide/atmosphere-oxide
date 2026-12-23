// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

/// Tells where devices find the memory of the program.
///
/// Drivers use it to hand buffers to devices. They keep the buffer borrowed
/// until the device is done with it.
///
/// # Safety
///
/// For any buffer that Rust code can have a reference to, `address` must return
/// the address at which devices see its first byte, and they must see the other
/// bytes right after it.
#[doc(alias = "GetPhysicalAddress")]
pub unsafe trait DmaMemory {
    fn address(&self, buffer: *const u8) -> u64;
}

// SAFETY: It returns what the implementation behind the reference returns.
unsafe impl<M: DmaMemory + ?Sized> DmaMemory for &M {
    fn address(&self, buffer: *const u8) -> u64 {
        (**self).address(buffer)
    }
}

/// The memory of a program that runs without address translation.
#[derive(Debug)]
pub struct IdentityMemory(());

impl IdentityMemory {
    /// # Safety
    ///
    /// Virtual addresses must be equal to the addresses that devices use.
    pub const unsafe fn new() -> Self {
        Self(())
    }
}

// SAFETY: `new` promises that the addresses are the same.
unsafe impl DmaMemory for IdentityMemory {
    fn address(&self, buffer: *const u8) -> u64 {
        buffer.expose_provenance() as u64
    }
}
