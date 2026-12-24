// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::ops::DerefMut;

use ams_os::memory::ProcessMemoryRegion;
use ams_results::Result;
use ams_ro::ModuleId;
use ams_svc::MemoryPermission;
use ams_svc_user::Handle;

/// What the service needs from the rest of the system.
pub trait System: Send + Sync + 'static {
    /// Memory of another process, until it is dropped.
    type Memory: DerefMut<Target = [u8]> + Send;

    /// See `ams_os::memory::map_process_code_memory`.
    fn map_code(&self, process: Handle, regions: &[ProcessMemoryRegion]) -> Result<u64>;

    /// See `ams_os::memory::unmap_process_code_memory`.
    fn unmap_code(&self, process: Handle, address: u64, regions: &[ProcessMemoryRegion]) -> Result;

    /// See `ams_os::memory::set_process_memory_permission`.
    fn set_permission(
        &self,
        process: Handle,
        address: u64,
        size: u64,
        permission: MemoryPermission,
    ) -> Result;

    /// See `ams_os::memory::ProcessMemory::map`.
    ///
    /// # Safety
    ///
    /// Nothing else may access the memory until the value is dropped.
    unsafe fn map(&self, process: Handle, address: u64, size: usize) -> Result<Self::Memory>;

    /// Returns whether the console is one for developers, whose lists have other signatures.
    #[doc(alias = "IsDevelopmentHardware")]
    fn is_development(&self) -> bool;

    /// Returns whether modules need no signatures.
    #[doc(alias = "ShouldEaseNroRestriction")]
    fn is_restriction_eased(&self) -> bool;

    /// Applies the patches of the user.
    #[doc(alias = "LocateAndApplyIpsPatchesToModule")]
    fn apply_patches(&self, module_id: ModuleId, module: &mut [u8]);
}
