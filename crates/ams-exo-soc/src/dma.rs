// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::arch::asm;

use ams_dd::DataCache;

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
pub unsafe trait DmaMemory: DataCache {
    #[doc(alias = "GetPhysicalAddress")]
    fn address(&self, buffer: *const u8) -> u64;

    /// Finishes all memory accesses before it lets the program go on. This is
    /// necessary between accesses to a buffer and to the registers of a device.
    #[doc(alias = "DataSynchronizationBarrierInnerShareable")]
    fn synchronize(&self);
}

// SAFETY: It returns what the implementation behind the reference returns.
unsafe impl<M: DmaMemory + ?Sized> DmaMemory for &M {
    fn address(&self, buffer: *const u8) -> u64 {
        (**self).address(buffer)
    }

    fn synchronize(&self) {
        (**self).synchronize();
    }
}

/// The memory of a boot processor program, which runs without address
/// translation. `C` is its data cache.
#[derive(Debug)]
pub struct IdentityMemory<C> {
    cache: C,
}

impl<C: DataCache> IdentityMemory<C> {
    /// # Safety
    ///
    /// Virtual addresses must be equal to the addresses that devices use.
    pub const unsafe fn new(cache: C) -> Self {
        Self { cache }
    }

    pub const fn cache(&self) -> &C {
        &self.cache
    }
}

impl<C: DataCache> DataCache for IdentityMemory<C> {
    fn store(&self, buffer: &[u8]) {
        self.cache.store(buffer);
    }

    fn flush(&self, buffer: &[u8]) {
        self.cache.flush(buffer);
    }

    fn invalidate(&self, buffer: &mut [u8]) {
        self.cache.invalidate(buffer);
    }
}

// SAFETY: `new` promises that the addresses are the same.
unsafe impl<C: DataCache> DmaMemory for IdentityMemory<C> {
    fn address(&self, buffer: *const u8) -> u64 {
        buffer.expose_provenance() as u64
    }

    /// The boot processor does not reorder accesses, so only the compiler has
    /// to be stopped from doing so. A compiler fence would do the same, but on
    /// ARMv4T it becomes a call of a function that does not exist.
    fn synchronize(&self) {
        // SAFETY: There is no instruction in it.
        unsafe { asm!("", options(nostack, preserves_flags)) };
    }
}
