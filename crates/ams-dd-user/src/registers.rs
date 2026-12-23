// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_common::TargetFirmware;
use ams_dd::{PhysicalAddress, ProcessCalls, ProcessMapping, ProcessRegisters};
use ams_os::target_firmware;
use ams_reg::{Block, Mmio};
use ams_results::{Result, spl};
use ams_svc::lp64::SecureMonitorArguments;
use ams_svc_user::{
    call_secure_monitor, legacy_query_io_mapping, query_memory_mapping, read_write_register,
};

/// The calls to the kernel and to the secure monitor.
///
/// Only this crate can make one, because register writes through it are not checked.
#[derive(Debug)]
pub struct SystemCalls(());

impl ProcessCalls for SystemCalls {
    fn firmware(&self) -> TargetFirmware {
        target_firmware()
    }

    fn query_memory_mapping(&self, address: PhysicalAddress, size: u64) -> Result<(u64, u64)> {
        query_memory_mapping(address, size)
    }

    fn legacy_query_io_mapping(&self, address: PhysicalAddress, size: u64) -> Result<u64> {
        legacy_query_io_mapping(address, size)
    }

    fn read_write_register(&self, address: PhysicalAddress, mask: u32, value: u32) -> Result<u32> {
        // SAFETY: Who made the object with `call_registers` promised that this is fine.
        unsafe { read_write_register(address, mask, value) }
    }

    fn read_write_secure_register(
        &self,
        address: PhysicalAddress,
        mask: u32,
        value: u32,
    ) -> Result<u32> {
        const ATMOSPHERE_READ_WRITE_REGISTER: u64 = 0xF000_0002;

        let mut arguments = SecureMonitorArguments { r: [0; 8] };
        arguments.r[..4].copy_from_slice(&[
            ATMOSPHERE_READ_WRITE_REGISTER,
            address,
            mask.into(),
            value.into(),
        ]);
        // SAFETY: As above. The function has no pointers.
        unsafe { call_secure_monitor(&mut arguments) };
        match arguments.r[0] as u32 {
            0 => Ok(arguments.r[1] as u32),
            error @ 1..=99 => Err(spl::MODULE.error(error as u16)),
            _ => Err(spl::UNEXPECTED_SECURE_MONITOR_RESULT),
        }
    }
}

/// Returns access to the registers of `B` at a physical address, which the kernel mapped into this
/// process.
///
/// # Safety
///
/// The registers at `address` must be those of `B`, and accesses to them must not break memory safety
/// through their effects, as for [`Mmio::new`].
///
/// # Panics
///
/// Panics if the registers are not mapped, because the description of the program lacks them.
#[doc(alias = "GetIoMapping")]
pub unsafe fn map_registers<B: Block>(address: PhysicalAddress) -> Mmio<B> {
    let mapping = ProcessMapping(SystemCalls(()));
    // SAFETY: The caller promises this.
    let registers = unsafe { ams_dd::map_registers(&mapping, address) };
    registers.unwrap_or_else(|| panic!("no mapping for {address:#x}"))
}

/// Returns access to the registers of `B` at a physical address through calls.
///
/// # Safety
///
/// As for [`map_registers`].
pub const unsafe fn call_registers<B: Block>(
    address: PhysicalAddress,
) -> ProcessRegisters<B, SystemCalls> {
    // SAFETY: The caller promises this.
    unsafe { ProcessRegisters::new(SystemCalls(()), address) }
}
