// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_ldr::ModuleInfo;
use ams_sf::{ClientProcessId, CopyHandle, OutArray, Result, interface};

interface! {
    /// `ldr:ro` and, since 7.0.0, `ro:1` for modules of plugins.
    pub trait IRoInterface(0xA52C_55A9) => RoInterfaceClient {
        /// Returns the address of the module.
        [0] fn map_manual_load_module_memory(
            &self,
            client: ClientProcessId,
            nro_address: u64,
            nro_size: u64,
            bss_address: u64,
            bss_size: u64,
        ) -> Result<u64>;
        [1] fn unmap_manual_load_module_memory(&self, client: ClientProcessId, nro_address: u64)
            -> Result;
        [2] fn register_module_info(
            &self,
            client: ClientProcessId,
            nrr_address: u64,
            nrr_size: u64,
        ) -> Result;
        [3] fn unregister_module_info(&self, client: ClientProcessId, nrr_address: u64) -> Result;
        /// Must be the first request.
        [4] fn register_process_handle(&self, client: ClientProcessId, process: CopyHandle)
            -> Result;
        [10, V7_0_0..] fn register_module_info_with_user_process_handle(
            &self,
            client: ClientProcessId,
            nrr_address: u64,
            nrr_size: u64,
            process: CopyHandle,
        ) -> Result;
    }
}

interface! {
    /// `ro:dmnt`, for debuggers.
    pub trait IDebugMonitorInterface(0xBBA1_1B0A) => DebugMonitorInterfaceClient {
        /// Returns the number of modules.
        [0] fn get_process_module_info(
            &self,
            modules: OutArray<'_, ModuleInfo>,
            process_id: u64,
        ) -> Result<u32>;
    }
}
