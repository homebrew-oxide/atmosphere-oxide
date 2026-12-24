// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_sf::{
    InBuffer, InStruct, MapAlias, OutArray, OutBuffer, OutCopyHandle, OutStruct, Result, interface,
};
use ams_svc_user::MemoryInfo;

use crate::{CheatDefinition, CheatEntry, CheatProcessMetadata, FrozenAddressEntry};

interface! {
    /// `dmnt:cht`, which attaches to the running application and runs cheats on it.
    pub trait ICheatInterface(0) => CheatInterfaceClient {
        [65000] fn has_cheat_process(&self) -> Result<bool>;
        /// Returns an event that is signaled when a process is attached or detached.
        [65001] fn get_cheat_process_event(&self) -> Result<OutCopyHandle>;
        [65002] fn get_cheat_process_metadata(&self) -> Result<CheatProcessMetadata>;
        [65003] fn force_open_cheat_process(&self) -> Result;
        [65004] fn pause_cheat_process(&self) -> Result;
        [65005] fn resume_cheat_process(&self) -> Result;
        [65006] fn force_close_cheat_process(&self) -> Result;

        [65100] fn get_cheat_process_mapping_count(&self) -> Result<u64>;
        /// Returns the number of mappings.
        [65101] fn get_cheat_process_mappings(
            &self,
            mappings: OutArray<'_, MemoryInfo>,
            offset: u64,
        ) -> Result<u64>;
        [65102] fn read_cheat_process_memory(
            &self,
            buffer: OutBuffer<'_>,
            address: u64,
            size: u64,
        ) -> Result;
        [65103] fn write_cheat_process_memory(
            &self,
            buffer: InBuffer<'_>,
            address: u64,
            size: u64,
        ) -> Result;
        [65104] fn query_cheat_process_memory(&self, address: u64) -> Result<MemoryInfo>;

        [65200] fn get_cheat_count(&self) -> Result<u64>;
        /// Returns the number of cheats.
        [65201] fn get_cheats(
            &self,
            cheats: OutArray<'_, CheatEntry>,
            offset: u64,
        ) -> Result<u64>;
        [65202] fn get_cheat_by_id(
            &self,
            cheat: OutStruct<'_, CheatEntry, MapAlias>,
            cheat_id: u32,
        ) -> Result;
        [65203] fn toggle_cheat(&self, cheat_id: u32) -> Result;
        /// Returns the ID of the cheat.
        [65204] fn add_cheat(
            &self,
            cheat: InStruct<'_, CheatDefinition, MapAlias>,
            is_enabled: bool,
        ) -> Result<u32>;
        [65205] fn remove_cheat(&self, cheat_id: u32) -> Result;
        [65206] fn read_static_register(&self, index: u8) -> Result<u64>;
        [65207] fn write_static_register(&self, index: u8, value: u64) -> Result;
        [65208] fn reset_static_registers(&self) -> Result;
        [65209] fn set_master_cheat(
            &self,
            cheat: InStruct<'_, CheatDefinition, MapAlias>,
        ) -> Result;

        [65300] fn get_frozen_address_count(&self) -> Result<u64>;
        /// Returns the number of addresses.
        [65301] fn get_frozen_addresses(
            &self,
            addresses: OutArray<'_, FrozenAddressEntry>,
            offset: u64,
        ) -> Result<u64>;
        [65302] fn get_frozen_address(&self, address: u64) -> Result<FrozenAddressEntry>;
        /// Returns the value that the address keeps.
        [65303] fn enable_frozen_address(&self, address: u64, width: u64) -> Result<u64>;
        [65304] fn disable_frozen_address(&self, address: u64) -> Result;
    }
}
