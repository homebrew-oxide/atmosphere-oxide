// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The commands of `dmnt:cht`.

use ams_dmnt::{
    CheatDefinition, CheatEntry, CheatProcessMetadata, FrozenAddressEntry, ICheatInterface,
    MAX_OPCODES,
};
use ams_results::Result;
use ams_results::dmnt::cheat::{
    CHEAT_CANNOT_DISABLE, CHEAT_INVALID, CHEAT_NOT_ATTACHED, CHEAT_NULL_BUFFER,
    CHEAT_OUT_OF_RESOURCE, CHEAT_UNKNOWN_ID, FROZEN_ADDRESS_ALREADY_EXISTS,
    FROZEN_ADDRESS_INVALID_WIDTH, FROZEN_ADDRESS_NOT_FOUND,
};
use ams_sf::{InBuffer, InStruct, MapAlias, OutArray, OutBuffer, OutCopyHandle, OutStruct};
use ams_svc_user::MemoryInfo;

use crate::cheats::MAX_CHEATS;
use crate::manager::CheatManager;

/// Copies elements to a client and returns their number.
fn copy<T: bytemuck::NoUninit>(
    mut target: OutArray<'_, T>,
    source: impl Iterator<Item = T>,
) -> u64 {
    let mut count = 0;
    for value in source.take(target.len()) {
        target.set(count, &value);
        count += 1;
    }
    count as u64
}

fn check_definition(cheat: &CheatDefinition) -> Result {
    match cheat.num_opcodes as usize {
        1..=MAX_OPCODES => Ok(()),
        _ => Err(CHEAT_INVALID),
    }
}

impl ICheatInterface for CheatManager {
    fn has_cheat_process(&self) -> Result<bool> {
        Ok(self.attached_state().is_ok())
    }

    fn get_cheat_process_event(&self) -> Result<OutCopyHandle> {
        let event = self.process_event.readable();
        Ok(event.map_or(OutCopyHandle::NONE, OutCopyHandle::Kept))
    }

    fn get_cheat_process_metadata(&self) -> Result<CheatProcessMetadata> {
        Ok(self.attached_state()?.process.metadata)
    }

    fn force_open_cheat_process(&self) -> Result {
        self.attach(false).map_err(|_| CHEAT_NOT_ATTACHED)
    }

    fn pause_cheat_process(&self) -> Result {
        self.pause(&mut self.attached_state()?.process)
    }

    fn resume_cheat_process(&self) -> Result {
        self.resume(&mut self.attached_state()?.process);
        Ok(())
    }

    fn force_close_cheat_process(&self) -> Result {
        self.close(&mut self.state());
        Ok(())
    }

    fn get_cheat_process_mapping_count(&self) -> Result<u64> {
        Ok(self.attached_state()?.process.mappings().count() as u64)
    }

    fn get_cheat_process_mappings(
        &self,
        mappings: OutArray<'_, MemoryInfo>,
        offset: u64,
    ) -> Result<u64> {
        if mappings.is_empty() {
            return Err(CHEAT_NULL_BUFFER);
        }
        let state = self.attached_state()?;
        Ok(copy(
            mappings,
            state.process.mappings().skip(offset as usize),
        ))
    }

    fn read_cheat_process_memory(
        &self,
        mut buffer: OutBuffer<'_>,
        address: u64,
        size: u64,
    ) -> Result {
        if buffer.is_empty() {
            return Err(CHEAT_NULL_BUFFER);
        }
        let mut state = self.attached_state()?;
        let state = &mut *state;
        let size = buffer.len().min(size as usize);
        let mut offset = 0;
        // The kernel tells what is wrong with a size of zero.
        loop {
            let count = state.buffer.len().min(size - offset);
            let bytes = &mut state.buffer[..count];
            state
                .process
                .read(address.wrapping_add(offset as u64), bytes)?;
            buffer.skip(offset).copy_from(bytes);
            offset += count;
            if offset == size {
                return Ok(());
            }
        }
    }

    fn write_cheat_process_memory(&self, buffer: InBuffer<'_>, address: u64, size: u64) -> Result {
        if buffer.is_empty() {
            return Err(CHEAT_NULL_BUFFER);
        }
        let mut state = self.attached_state()?;
        let state = &mut *state;
        let size = buffer.len().min(size as usize);
        let mut offset = 0;
        loop {
            let count = state.buffer.len().min(size - offset);
            let bytes = &mut state.buffer[..count];
            buffer.skip(offset).copy_to(bytes);
            state
                .process
                .write(address.wrapping_add(offset as u64), bytes)?;
            offset += count;
            if offset == size {
                break;
            }
        }
        state.process.frozen.update(address, size, |offset, bytes| {
            buffer.skip(offset).copy_to(bytes);
        });
        Ok(())
    }

    fn query_cheat_process_memory(&self, address: u64) -> Result<MemoryInfo> {
        self.attached_state()?.process.query(address)
    }

    fn get_cheat_count(&self) -> Result<u64> {
        Ok(self.attached_state()?.cheats.iter().count() as u64)
    }

    fn get_cheats(&self, cheats: OutArray<'_, CheatEntry>, offset: u64) -> Result<u64> {
        if cheats.is_empty() {
            return Err(CHEAT_NULL_BUFFER);
        }
        let state = self.attached_state()?;
        let found = state.cheats.iter().skip(offset as usize);
        Ok(copy(cheats, found.copied()))
    }

    fn get_cheat_by_id(
        &self,
        mut cheat: OutStruct<'_, CheatEntry, MapAlias>,
        cheat_id: u32,
    ) -> Result {
        let mut state = self.attached_state()?;
        cheat.write(state.cheats.get_mut(cheat_id).ok_or(CHEAT_UNKNOWN_ID)?);
        Ok(())
    }

    fn toggle_cheat(&self, cheat_id: u32) -> Result {
        let mut state = self.attached_state()?;
        let cheat = state.cheats.get_mut(cheat_id).ok_or(CHEAT_UNKNOWN_ID)?;
        if cheat_id == 0 {
            return Err(CHEAT_CANNOT_DISABLE);
        }
        cheat.enabled = (!cheat.is_enabled()).into();
        state.needs_reload = true;
        Ok(())
    }

    fn add_cheat(
        &self,
        cheat: InStruct<'_, CheatDefinition, MapAlias>,
        is_enabled: bool,
    ) -> Result<u32> {
        let mut state = self.attached_state()?;
        let cheat = cheat.read();
        check_definition(&cheat)?;
        let id = state.cheats.add(&cheat, is_enabled);
        let id = id.ok_or(CHEAT_OUT_OF_RESOURCE)?;
        state.needs_reload = true;
        Ok(id)
    }

    fn remove_cheat(&self, cheat_id: u32) -> Result {
        let mut state = self.attached_state()?;
        if cheat_id as usize >= MAX_CHEATS {
            return Err(CHEAT_UNKNOWN_ID);
        }
        state.cheats.remove(cheat_id as usize);
        state.needs_reload = true;
        Ok(())
    }

    fn read_static_register(&self, index: u8) -> Result<u64> {
        Ok(self.attached_state()?.machine.static_register(index.into()))
    }

    fn write_static_register(&self, index: u8, value: u64) -> Result {
        let mut state = self.attached_state()?;
        state.machine.set_static_register(index.into(), value);
        Ok(())
    }

    fn reset_static_registers(&self) -> Result {
        self.attached_state()?.machine.reset_static_registers();
        Ok(())
    }

    fn set_master_cheat(&self, cheat: InStruct<'_, CheatDefinition, MapAlias>) -> Result {
        let mut state = self.attached_state()?;
        let cheat = cheat.read();
        check_definition(&cheat)?;
        state.cheats.set_master(&cheat);
        state.needs_reload = true;
        Ok(())
    }

    fn get_frozen_address_count(&self) -> Result<u64> {
        Ok(self.attached_state()?.process.frozen.entries().len() as u64)
    }

    fn get_frozen_addresses(
        &self,
        addresses: OutArray<'_, FrozenAddressEntry>,
        offset: u64,
    ) -> Result<u64> {
        if addresses.is_empty() {
            return Err(CHEAT_NULL_BUFFER);
        }
        let state = self.attached_state()?;
        let found = state.process.frozen.entries().iter().skip(offset as usize);
        Ok(copy(addresses, found.copied()))
    }

    fn get_frozen_address(&self, address: u64) -> Result<FrozenAddressEntry> {
        let state = self.attached_state()?;
        let entry = state.process.frozen.get(address);
        entry.copied().ok_or(FROZEN_ADDRESS_NOT_FOUND)
    }

    fn enable_frozen_address(&self, address: u64, width: u64) -> Result<u64> {
        if !matches!(width, 1 | 2 | 4 | 8) {
            return Err(FROZEN_ADDRESS_INVALID_WIDTH);
        }
        let mut state = self.attached_state()?;
        let process = &mut state.process;
        if process.frozen.get(address).is_some() {
            return Err(FROZEN_ADDRESS_ALREADY_EXISTS);
        }
        let mut bytes = [0; 8];
        process.read(address, &mut bytes[..width as usize])?;
        let value = u64::from_le_bytes(bytes);
        let entry = FrozenAddressEntry::new(address, value, width as u8);
        process.frozen.insert(entry)?;
        Ok(value)
    }

    fn disable_frozen_address(&self, address: u64) -> Result {
        self.attached_state()?.process.frozen.remove(address)
    }
}
