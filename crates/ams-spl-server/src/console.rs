// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_dd_user::DeviceAddressSpace;
use ams_os::expect_success;
use ams_spl::smc::Console;
use ams_svc::{DeviceName, Handle, MemoryPermission};

use crate::platform::{EngineMemory, Platform};

impl Platform for Console {
    type EngineMemory = DeviceAddressSpace;

    fn attach_engine(&self) -> DeviceAddressSpace {
        let space = expect_success(DeviceAddressSpace::new(0, 1 << 32));
        // SAFETY: There is no memory in the address space yet.
        expect_success(unsafe { space.attach(DeviceName::SE) });
        space
    }

    fn update_target_firmware(&self) {
        ams_runtime::update_target_firmware();
    }
}

impl EngineMemory for DeviceAddressSpace {
    unsafe fn map(
        &self,
        address: usize,
        size: usize,
        device_address: u32,
        permission: MemoryPermission,
    ) {
        // SAFETY: The caller promises that the engine may access the memory.
        let result = unsafe {
            self.map_aligned(
                Handle::CURRENT_PROCESS,
                address as u64,
                size as u64,
                device_address.into(),
                permission,
            )
        };
        expect_success(result);
    }

    unsafe fn unmap(&self, address: usize, size: usize, device_address: u32) {
        // SAFETY: The caller promises that the engine is done with the memory.
        unsafe {
            DeviceAddressSpace::unmap(
                self,
                Handle::CURRENT_PROCESS,
                address as u64,
                size as u64,
                device_address.into(),
            )
        };
    }
}
