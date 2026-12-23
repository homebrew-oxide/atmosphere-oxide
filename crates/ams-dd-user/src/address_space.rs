// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_dd::DeviceVirtualAddress;
use ams_os::{MEMORY_PAGE_SIZE, abort_with, expect_success};
use ams_results::{Error, Result, dd, svc};
use ams_svc::{
    DeviceName, Handle, MapDeviceAddressSpaceFlag, MapDeviceAddressSpaceOption, MemoryPermission,
};
use ams_svc_user::{
    OwnedHandle, attach_device_address_space, create_device_address_space,
    detach_device_address_space, map_device_address_space_aligned,
    map_device_address_space_by_force, unmap_device_address_space,
};

/// The memory that a device behind the SMMU can reach.
///
/// Addresses and sizes have to be multiples of the page size.
#[derive(Debug)]
#[doc(alias = "DeviceAddressSpaceType")]
pub struct DeviceAddressSpace(OwnedHandle);

impl DeviceAddressSpace {
    /// The mappings of a process and a device must have the same offset in blocks of this size for
    /// [`Self::map_aligned`].
    const BLOCK_SIZE: u64 = 0x40_0000;

    /// Creates an empty address space for the given range of device addresses.
    #[doc(alias = "CreateDeviceAddressSpace")]
    pub fn new(address: DeviceVirtualAddress, size: u64) -> Result<Self> {
        debug_assert!(size > 0 && is_aligned(address) && is_aligned(size));
        match create_device_address_space(address, size) {
            Ok(handle) => Ok(Self(handle)),
            Err(svc::OUT_OF_MEMORY) => Err(dd::OUT_OF_MEMORY),
            Err(svc::OUT_OF_RESOURCE) => Err(dd::OUT_OF_RESOURCE),
            Err(error) => abort_with(error),
        }
    }

    #[doc(alias = "AttachDeviceAddressSpaceHandle")]
    pub const fn from_handle(handle: OwnedHandle) -> Self {
        Self(handle)
    }

    #[doc(alias = "GetDeviceAddressSpaceHandle")]
    pub fn handle(&self) -> Handle {
        self.0.raw()
    }

    /// Lets a device use the address space.
    ///
    /// # Safety
    ///
    /// The device accesses the memory in the address space without regard for Rust references.
    #[doc(alias = "AttachDeviceAddressSpace")]
    pub unsafe fn attach(&self, device: DeviceName) -> Result {
        // SAFETY: The caller promises this.
        match unsafe { attach_device_address_space(device, self.handle()) } {
            Err(svc::OUT_OF_MEMORY) => Err(dd::OUT_OF_MEMORY),
            result => {
                expect_success(result);
                Ok(())
            }
        }
    }

    #[doc(alias = "DetachDeviceAddressSpace")]
    pub fn detach(&self, device: DeviceName) {
        expect_success(detach_device_address_space(device, self.handle()));
    }

    /// Maps memory of a process.
    ///
    /// # Safety
    ///
    /// Until the memory is unmapped, all devices with this address space can access it without regard
    /// for Rust references.
    ///
    /// # Panics
    ///
    /// Panics if the two addresses have different offsets in a block of 4 MiB.
    #[doc(alias = "MapDeviceAddressSpaceAligned")]
    pub unsafe fn map_aligned(
        &self,
        process: Handle,
        address: u64,
        size: u64,
        device_address: DeviceVirtualAddress,
        permission: MemoryPermission,
    ) -> Result {
        check_range(address, size, device_address);
        assert_eq!(
            address % Self::BLOCK_SIZE,
            device_address % Self::BLOCK_SIZE,
            "different offsets in the block"
        );
        let option =
            MapDeviceAddressSpaceOption::encode(permission, MapDeviceAddressSpaceFlag::empty());
        // SAFETY: The caller promises this.
        let result = unsafe {
            map_device_address_space_aligned(
                self.handle(),
                process,
                address,
                size,
                device_address,
                option,
            )
        };
        result.map_err(convert_map_error)
    }

    /// Like [`Self::map_aligned`], but for any two addresses. This needs more memory in the kernel.
    ///
    /// # Safety
    ///
    /// As for [`Self::map_aligned`].
    #[doc(alias = "MapDeviceAddressSpaceNotAligned")]
    pub unsafe fn map_not_aligned(
        &self,
        process: Handle,
        address: u64,
        size: u64,
        device_address: DeviceVirtualAddress,
        permission: MemoryPermission,
    ) -> Result {
        check_range(address, size, device_address);
        let option =
            MapDeviceAddressSpaceOption::encode(permission, MapDeviceAddressSpaceFlag::empty());
        // SAFETY: The caller promises this.
        let result = unsafe {
            map_device_address_space_by_force(
                self.handle(),
                process,
                address,
                size,
                device_address,
                option,
            )
        };
        result.map_err(convert_map_error)
    }

    /// Unmaps memory again.
    ///
    /// # Safety
    ///
    /// The devices must not need the mapping any more.
    #[doc(alias = "UnmapDeviceAddressSpace")]
    pub unsafe fn unmap(
        &self,
        process: Handle,
        address: u64,
        size: u64,
        device_address: DeviceVirtualAddress,
    ) {
        check_range(address, size, device_address);
        // SAFETY: The caller promises this.
        let result = unsafe {
            unmap_device_address_space(self.handle(), process, address, size, device_address)
        };
        expect_success(result);
    }
}

const fn is_aligned(value: u64) -> bool {
    value.is_multiple_of(MEMORY_PAGE_SIZE as u64)
}

fn check_range(address: u64, size: u64, device_address: DeviceVirtualAddress) {
    debug_assert!(size > 0 && [address, size, device_address].into_iter().all(is_aligned));
    debug_assert!(
        address.checked_add(size).is_some() && device_address.checked_add(size).is_some()
    );
}

fn convert_map_error(error: Error) -> Error {
    match error {
        svc::INVALID_HANDLE => dd::INVALID_HANDLE,
        svc::OUT_OF_MEMORY => dd::OUT_OF_MEMORY,
        svc::OUT_OF_RESOURCE => dd::OUT_OF_RESOURCE,
        svc::INVALID_CURRENT_MEMORY => dd::INVALID_MEMORY_STATE,
        error => abort_with(error),
    }
}
