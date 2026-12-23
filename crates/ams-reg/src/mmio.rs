// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;
use core::marker::PhantomData;
use core::ptr;

use crate::{Block, Register, RegisterValue, Registers};

/// The registers of block `B` at a fixed address.
///
/// A driver that owns this value is the only user of the registers, unless the
/// code that made it made another one for the same address. References also
/// implement [`Registers`], but nothing orders or locks accesses through them,
/// so a change made with [`Registers::modify`] can get lost if someone else
/// changes the register at the same time.
pub struct Mmio<B> {
    address: usize,
    marker: PhantomData<fn() -> B>,
}

impl<B: Block> Mmio<B> {
    /// # Safety
    ///
    /// As long as the result is in use, on any thread or core:
    ///
    /// - `address` must be aligned to 8 bytes and `B::SIZE` bytes from there
    ///   must be mapped for volatile reads and writes.
    /// - No Rust object may live there, unless it is only accessed through this
    ///   type.
    /// - No register access may break memory safety through its effects. The
    ///   caller takes responsibility for what the device does, for example for
    ///   the memory that it is told to write to.
    pub const unsafe fn new(address: usize) -> Self {
        Self {
            address,
            marker: PhantomData,
        }
    }

    pub const fn address(&self) -> usize {
        self.address
    }
}

impl<B: Block> Registers<B> for Mmio<B> {
    #[inline]
    fn read<T: RegisterValue>(&self, register: Register<B, T>) -> T {
        let pointer = ptr::with_exposed_provenance::<T>(self.address + register.offset());
        // SAFETY: `Register` is aligned and in the block, and `new` promises
        // that all of the block is mapped.
        unsafe { pointer.read_volatile() }
    }

    #[inline]
    fn write<T: RegisterValue>(&self, register: Register<B, T>, value: T) {
        let pointer = ptr::with_exposed_provenance_mut::<T>(self.address + register.offset());
        // SAFETY: As for `read`. `new` also covers what the write causes.
        unsafe { pointer.write_volatile(value) };
    }
}

impl<B> fmt::Debug for Mmio<B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Mmio({:#x})", self.address)
    }
}
