// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_os::memory::TransferMemory;
use ams_results::{Result, os};
use ams_sf::CopyHandle;
use ams_svc::MemoryPermission;

/// Memory that the client lends for the installation.
pub struct TransferBuffer(TransferMemory);

impl TransferBuffer {
    pub fn map(handle: CopyHandle, size: u64) -> Result<Self> {
        let handle = handle.0.ok_or(os::INVALID_HANDLE)?;
        let size = usize::try_from(size)
            .ok()
            .filter(|size| *size != 0 && size.is_multiple_of(0x1000))
            .ok_or(os::INVALID_TRANSFER_MEMORY_SIZE)?;
        let mut memory = TransferMemory::from_handle(handle, size);
        memory.map(MemoryPermission::NONE)?;
        Ok(Self(memory))
    }
}

impl AsMut<[u8]> for TransferBuffer {
    fn as_mut(&mut self) -> &mut [u8] {
        let memory = self.0.memory().expect("the memory is mapped");
        // SAFETY: The memory stays mapped until the drop. The kernel only maps it with this
        // permission if its owner has no access, and nobody else in this program has the address.
        unsafe { &mut *memory }
    }
}
