// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;
use core::marker::PhantomData;

use ams_common::TargetFirmware;
use ams_reg::{Block, FieldSet, Register, RegisterValue, Registers};
use ams_results::{Result, svc};
use ams_util::align;

use crate::{IoMapping, PhysicalAddress};

const PAGE_SIZE: u64 = 0x1000;

/// The calls that give a user process access to device registers.
pub trait ProcessCalls {
    /// Returns the version of the system that the process runs on.
    fn firmware(&self) -> TargetFirmware;

    /// `QueryMemoryMapping`, which returns the virtual address and the size of
    /// the mapped region. It exists since 10.0.0.
    fn query_memory_mapping(&self, address: PhysicalAddress, size: u64) -> Result<(u64, u64)>;

    /// `QueryIoMapping` of versions before 10.0.0.
    fn legacy_query_io_mapping(&self, address: PhysicalAddress, size: u64) -> Result<u64>;

    /// `ReadWriteRegister`. It changes the bits in `mask` and returns the old
    /// value.
    fn read_write_register(&self, address: PhysicalAddress, mask: u32, value: u32) -> Result<u32>;

    /// `AtmosphereReadWriteRegister` of the secure monitor, which works like
    /// [`Self::read_write_register`].
    fn read_write_secure_register(
        &self,
        address: PhysicalAddress,
        mask: u32,
        value: u32,
    ) -> Result<u32>;
}

impl<C: ProcessCalls + ?Sized> ProcessCalls for &C {
    fn firmware(&self) -> TargetFirmware {
        (**self).firmware()
    }

    fn query_memory_mapping(&self, address: PhysicalAddress, size: u64) -> Result<(u64, u64)> {
        (**self).query_memory_mapping(address, size)
    }

    fn legacy_query_io_mapping(&self, address: PhysicalAddress, size: u64) -> Result<u64> {
        (**self).legacy_query_io_mapping(address, size)
    }

    fn read_write_register(&self, address: PhysicalAddress, mask: u32, value: u32) -> Result<u32> {
        (**self).read_write_register(address, mask, value)
    }

    fn read_write_secure_register(
        &self,
        address: PhysicalAddress,
        mask: u32,
        value: u32,
    ) -> Result<u32> {
        (**self).read_write_secure_register(address, mask, value)
    }
}

/// The registers that the kernel mapped into the current process.
#[derive(Clone, Copy, Debug)]
pub struct ProcessMapping<C>(pub C);

impl<C: ProcessCalls> IoMapping for ProcessMapping<C> {
    /// # Panics
    ///
    /// Panics if the kernel refuses for another reason than a missing mapping.
    fn query(&self, address: PhysicalAddress, size: usize) -> Option<usize> {
        let calls = &self.0;
        let page = align::align_down_u64(address, PAGE_SIZE);
        let offset = address - page;
        let size = size as u64 + offset;

        let result = if calls.firmware() >= TargetFirmware::V10_0_0 {
            calls
                .query_memory_mapping(page, size)
                .map(|(mapped, region_size)| {
                    debug_assert!(region_size >= size);
                    mapped
                })
        } else {
            calls.legacy_query_io_mapping(page, size)
        };
        match result {
            Ok(mapped) => Some((mapped + offset) as usize),
            Err(svc::NOT_FOUND) => None,
            Err(error) => panic!("no mapping for {address:#x}: {error}"),
        }
    }
}

/// Registers that a process can only reach through calls, because they are not
/// mapped for it.
///
/// Power management registers belong to the secure monitor, all others go
/// through the kernel. Only 32-bit registers work.
#[doc(alias = "ReadIoRegister")]
#[doc(alias = "WriteIoRegister")]
#[doc(alias = "ReadModifyWriteIoRegister")]
pub struct ProcessRegisters<B, C> {
    calls: C,
    address: PhysicalAddress,
    marker: PhantomData<fn() -> B>,
}

impl<B: Block, C: ProcessCalls> ProcessRegisters<B, C> {
    /// # Safety
    ///
    /// The registers at `address` must be those of `B`, and accesses to them
    /// must not break memory safety through their effects, as for
    /// [`Mmio::new`](ams_reg::Mmio::new).
    pub const unsafe fn new(calls: C, address: PhysicalAddress) -> Self {
        Self {
            calls,
            address,
            marker: PhantomData,
        }
    }

    fn read_write<T: RegisterValue>(&self, register: Register<B, T>, mask: u32, value: u32) -> u32 {
        const {
            assert!(
                size_of::<T>() == size_of::<u32>(),
                "only 32-bit registers can be accessed through calls"
            );
        }
        let address = self.address + register.offset() as u64;
        let result = if is_pmc_address(address) {
            self.calls.read_write_secure_register(address, mask, value)
        } else {
            self.calls.read_write_register(address, mask, value)
        };
        match result {
            Ok(value) => value,
            Err(error) => panic!("no access to the register at {address:#x}: {error}"),
        }
    }
}

const fn is_pmc_address(address: PhysicalAddress) -> bool {
    matches!(address, 0x7000_E400..=0x7000_EFFF)
}

/// # Panics
///
/// Every access panics if the process has no permission for the register.
impl<B: Block, C: ProcessCalls> Registers<B> for ProcessRegisters<B, C> {
    fn read<T: RegisterValue>(&self, register: Register<B, T>) -> T {
        T::from_u32(self.read_write(register, 0, 0))
    }

    fn write<T: RegisterValue>(&self, register: Register<B, T>, value: T) {
        self.read_write(register, u32::MAX, value.low_u32());
    }

    /// Unlike changes to mapped registers, this is a single operation.
    fn modify<T: RegisterValue>(&self, register: Register<B, T>, fields: FieldSet<B>) {
        self.read_write(register, fields.mask(), fields.bits());
    }
}

impl<B, C> fmt::Debug for ProcessRegisters<B, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ProcessRegisters({:#x})", self.address)
    }
}
