// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_results::Result;
use ams_svc_user::{
    Handle, MemoryInfo, OwnedHandle, debug_active_process, query_debug_process_memory,
    read_debug_process_memory,
};
use bytemuck::Pod;

/// The process that crashed. It stands still while this exists.
#[derive(Debug)]
pub(crate) struct Process(OwnedHandle);

impl Process {
    #[doc(alias = "OpenProcess")]
    pub fn attach(process_id: u64) -> Result<Self> {
        debug_active_process(process_id).map(Self)
    }

    pub fn handle(&self) -> Handle {
        self.0.raw()
    }

    pub fn read(&self, address: u64, buffer: &mut [u8]) -> Result {
        read_debug_process_memory(buffer, self.handle(), address)
    }

    pub fn value<T: Pod>(&self, address: u64) -> Result<T> {
        let mut value = T::zeroed();
        self.read(address, bytemuck::bytes_of_mut(&mut value))?;
        Ok(value)
    }

    /// Returns the mapping at an address.
    pub fn mapping(&self, address: u64) -> Result<MemoryInfo> {
        let (mapping, _) = query_debug_process_memory(self.handle(), address)?;
        Ok(mapping)
    }
}
