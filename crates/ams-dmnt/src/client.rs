// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_os::{ClearMode, KernelEvent};
use ams_results::{Result, svc};
use ams_sf::Session;
use ams_sm::ServiceManager;
use ams_svc_user::MemoryInfo;

use crate::interface::CheatInterfaceClient;
use crate::{CheatDefinition, CheatEntry, CheatProcessMetadata, FrozenAddressEntry, SERVICE_NAME};

/// A session of `dmnt:cht`.
///
/// Most commands need a cheat process, which is the running application. The service attaches to it
/// at its start if there are cheats for it, or when [`Self::force_open_process`] asks for it.
///
/// The lists have an offset, to get them in pieces. Functions that fill a list return the number of
/// new elements.
#[derive(Debug)]
#[doc(alias = "dmntchtInitialize")]
pub struct CheatService {
    client: CheatInterfaceClient<Session>,
}

impl CheatService {
    pub fn open(services: &ServiceManager) -> Result<Self> {
        let session = services.get_service(SERVICE_NAME)?;
        Session::new(session).map(Self::from_session)
    }

    /// Uses a session of the service that is already open.
    pub fn from_session(session: Session) -> Self {
        Self {
            client: session.into(),
        }
    }

    #[doc(alias = "dmntchtHasCheatProcess")]
    pub fn has_process(&self) -> Result<bool> {
        self.client.has_cheat_process()
    }

    /// Returns an event that is signaled when the service attaches to a process or leaves it.
    #[doc(alias = "dmntchtGetCheatProcessEvent")]
    pub fn process_event(&self) -> Result<KernelEvent> {
        let event = self.client.get_cheat_process_event()?;
        Ok(KernelEvent::from_handles(
            Some(event.ok_or(svc::INVALID_HANDLE)?),
            None,
            ClearMode::Auto,
        ))
    }

    #[doc(alias = "dmntchtGetCheatProcessMetadata")]
    pub fn process_metadata(&self) -> Result<CheatProcessMetadata> {
        self.client.get_cheat_process_metadata()
    }

    /// Attaches to the running application, even if there are no cheats for it.
    #[doc(alias = "dmntchtForceOpenCheatProcess")]
    pub fn force_open_process(&self) -> Result {
        self.client.force_open_cheat_process()
    }

    /// Stops the process until [`Self::resume_process`].
    #[doc(alias = "dmntchtPauseCheatProcess")]
    pub fn pause_process(&self) -> Result {
        self.client.pause_cheat_process()
    }

    #[doc(alias = "dmntchtResumeCheatProcess")]
    pub fn resume_process(&self) -> Result {
        self.client.resume_cheat_process()
    }

    /// Leaves the process, which continues without cheats.
    #[doc(alias = "dmntchtForceCloseCheatProcess")]
    pub fn force_close_process(&self) -> Result {
        self.client.force_close_cheat_process()
    }

    /// Returns the number of mappings that the process can access.
    #[doc(alias = "dmntchtGetCheatProcessMappingCount")]
    pub fn mapping_count(&self) -> Result<u64> {
        self.client.get_cheat_process_mapping_count()
    }

    #[doc(alias = "dmntchtGetCheatProcessMappings")]
    pub fn mappings(&self, mappings: &mut [MemoryInfo], offset: u64) -> Result<usize> {
        let count = self.client.get_cheat_process_mappings(mappings, offset)?;
        Ok((count as usize).min(mappings.len()))
    }

    #[doc(alias = "dmntchtReadCheatProcessMemory")]
    pub fn read_memory(&self, address: u64, buffer: &mut [u8]) -> Result {
        let size = buffer.len() as u64;
        self.client.read_cheat_process_memory(buffer, address, size)
    }

    #[doc(alias = "dmntchtWriteCheatProcessMemory")]
    pub fn write_memory(&self, address: u64, data: &[u8]) -> Result {
        let size = data.len() as u64;
        self.client.write_cheat_process_memory(data, address, size)
    }

    #[doc(alias = "dmntchtQueryCheatProcessMemory")]
    pub fn query_memory(&self, address: u64) -> Result<MemoryInfo> {
        self.client.query_cheat_process_memory(address)
    }

    #[doc(alias = "dmntchtGetCheatCount")]
    pub fn cheat_count(&self) -> Result<u64> {
        self.client.get_cheat_count()
    }

    #[doc(alias = "dmntchtGetCheats")]
    pub fn cheats(&self, cheats: &mut [CheatEntry], offset: u64) -> Result<usize> {
        let count = self.client.get_cheats(cheats, offset)?;
        Ok((count as usize).min(cheats.len()))
    }

    #[doc(alias = "dmntchtGetCheatById")]
    pub fn cheat(&self, cheat_id: u32) -> Result<CheatEntry> {
        let mut cheat = CheatEntry::default();
        self.client.get_cheat_by_id(&mut cheat, cheat_id)?;
        Ok(cheat)
    }

    /// Enables a cheat that is disabled, and the other way around.
    #[doc(alias = "dmntchtToggleCheat")]
    pub fn toggle_cheat(&self, cheat_id: u32) -> Result {
        self.client.toggle_cheat(cheat_id)
    }

    /// Adds a cheat until the application ends, and returns its ID.
    #[doc(alias = "dmntchtAddCheat")]
    pub fn add_cheat(&self, cheat: &CheatDefinition, is_enabled: bool) -> Result<u32> {
        self.client.add_cheat(cheat, is_enabled)
    }

    #[doc(alias = "dmntchtRemoveCheat")]
    pub fn remove_cheat(&self, cheat_id: u32) -> Result {
        self.client.remove_cheat(cheat_id)
    }

    /// Reads a register that cheats and clients share.
    #[doc(alias = "dmntchtReadStaticRegister")]
    pub fn static_register(&self, index: u8) -> Result<u64> {
        self.client.read_static_register(index)
    }

    #[doc(alias = "dmntchtWriteStaticRegister")]
    pub fn set_static_register(&self, index: u8, value: u64) -> Result {
        self.client.write_static_register(index, value)
    }

    #[doc(alias = "dmntchtResetStaticRegisters")]
    pub fn reset_static_registers(&self) -> Result {
        self.client.reset_static_registers()
    }

    /// Replaces the cheat that always runs before the others.
    #[doc(alias = "dmntchtSetMasterCheat")]
    pub fn set_master_cheat(&self, cheat: &CheatDefinition) -> Result {
        self.client.set_master_cheat(cheat)
    }

    #[doc(alias = "dmntchtGetFrozenAddressCount")]
    pub fn frozen_address_count(&self) -> Result<u64> {
        self.client.get_frozen_address_count()
    }

    #[doc(alias = "dmntchtGetFrozenAddresses")]
    pub fn frozen_addresses(
        &self,
        addresses: &mut [FrozenAddressEntry],
        offset: u64,
    ) -> Result<usize> {
        let count = self.client.get_frozen_addresses(addresses, offset)?;
        Ok((count as usize).min(addresses.len()))
    }

    #[doc(alias = "dmntchtGetFrozenAddress")]
    pub fn frozen_address(&self, address: u64) -> Result<FrozenAddressEntry> {
        self.client.get_frozen_address(address)
    }

    /// Keeps the current value of 1, 2, 4 or 8 bytes and returns it.
    #[doc(alias = "dmntchtEnableFrozenAddress")]
    pub fn freeze_address(&self, address: u64, width: u64) -> Result<u64> {
        self.client.enable_frozen_address(address, width)
    }

    #[doc(alias = "dmntchtDisableFrozenAddress")]
    pub fn unfreeze_address(&self, address: u64) -> Result {
        self.client.disable_frozen_address(address)
    }
}
