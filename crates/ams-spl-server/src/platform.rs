// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_spl::smc::SecureMonitor;
use ams_svc::MemoryPermission;

/// The parts of the console below the server.
pub trait Platform: SecureMonitor + Send + Sync + 'static {
    type EngineMemory: EngineMemory;

    /// Gives the security engine an address space of 4 GiB without any memory.
    fn attach_engine(&self) -> Self::EngineMemory;

    /// Asks the secure monitor again for the version of the system.
    #[doc(alias = "InitializeVersionInternal")]
    fn update_target_firmware(&self);
}

/// The memory that the security engine can reach.
#[doc(alias = "DeviceAddressMapper")]
pub trait EngineMemory: Send + 'static {
    /// Maps memory of the program. The addresses and the size are multiples of the page size, and
    /// both addresses have the same offset in a block of 4 MiB.
    ///
    /// # Panics
    ///
    /// Panics if the kernel does not allow it.
    ///
    /// # Safety
    ///
    /// Until the memory is unmapped, the engine accesses it without regard for Rust references.
    unsafe fn map(
        &self,
        address: usize,
        size: usize,
        device_address: u32,
        permission: MemoryPermission,
    );

    /// Unmaps memory again.
    ///
    /// # Safety
    ///
    /// The engine must not need the mapping any more.
    unsafe fn unmap(&self, address: usize, size: usize, device_address: u32);
}
