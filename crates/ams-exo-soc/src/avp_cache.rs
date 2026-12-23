// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The data cache of the boot processor.

use ams_dd::DataCache;
use ams_reg::{Register, Registers};
use ams_tegra::Switch;
use ams_tegra::avp_cache::{
    self as regs, AvpCache, ConfigMmuTagMode, MaintenanceOpcode, MmuCfgAbortMode, MmuCmd,
};

#[doc(alias = "DataCacheLineSize")]
pub const LINE_SIZE: usize = 0x20;
#[doc(alias = "DataCacheSize")]
pub const CACHE_SIZE: usize = 32 * 1024;

/// For buffers of this size, the manual says to handle all lines of the cache.
const LARGE_BUFFER_SIZE: usize = CACHE_SIZE / 4;

const DRAM: (u32, u32) = (0x8000_0000, 0xFFFF_FFFF);
const IRAM: (u32, u32) = (0x4000_0000, 0x4003_FFFF);

/// The cache controller. It is for programs without address translation.
///
/// The cache writes through, so invalidating lines never loses data.
#[derive(Debug)]
pub struct BpmpCache<R> {
    registers: R,
}

impl<R: Registers<AvpCache>> BpmpCache<R> {
    pub const fn new(registers: R) -> Self {
        Self { registers }
    }

    fn is_enabled(&self) -> bool {
        self.registers.get(regs::CONFIG, regs::CONFIG_ENABLE_CACHE)
    }

    /// Turns on the cache for DRAM and IRAM.
    #[doc(alias = "InitializeDataCache")]
    pub fn enable(&self) {
        if self.is_enabled() {
            return;
        }
        self.registers
            .write_fields(regs::MMU_CMD, regs::MMU_CMD_CMD.value(MmuCmd::Init));
        self.registers.write_fields(
            regs::MMU_FALLBACK_ENTRY,
            regs::MMU_FALLBACK_ENTRY_WR_ENA.value(Switch::Enable)
                | regs::MMU_FALLBACK_ENTRY_RD_ENA.value(Switch::Enable)
                | regs::MMU_FALLBACK_ENTRY_EXE_ENA.value(Switch::Enable),
        );
        self.registers.write_fields(
            regs::MMU_CFG,
            regs::MMU_CFG_ABORT_MODE.value(MmuCfgAbortMode::StoreLast)
                | regs::MMU_CFG_TLB_ENA.value(Switch::Enable)
                | regs::MMU_CFG_SEQ_ENA.value(Switch::Enable),
        );

        self.registers.write(regs::MMU_SHADOW_COPY_MASK_0, 0);
        self.set_shadow_entry(0, DRAM);
        self.set_shadow_entry(1, IRAM);
        self.registers
            .write_fields(regs::MMU_CMD, regs::MMU_CMD_CMD.value(MmuCmd::CopyShadow));

        self.maintain_all(MaintenanceOpcode::InvalidWay);
        self.registers.write_fields(
            regs::CONFIG,
            regs::CONFIG_ENABLE_CACHE.value(true)
                | regs::CONFIG_FORCE_WRITE_THROUGH.value(true)
                | regs::CONFIG_MMU_TAG_MODE.value(ConfigMmuTagMode::Parallel)
                | regs::CONFIG_TAG_CHECK_ABORT_ON_ERROR.value(true),
        );
        // The hardware has a bug that makes a second time necessary.
        self.maintain_all(MaintenanceOpcode::InvalidWay);
    }

    fn set_shadow_entry(&self, index: usize, (first, last): (u32, u32)) {
        let entry = |register: Register<AvpCache>| register.add(index * 0x10);
        self.registers
            .write(entry(regs::MMU_SHADOW_ENTRY_0_MIN_ADDR), first);
        self.registers.write(
            entry(regs::MMU_SHADOW_ENTRY_0_MAX_ADDR),
            last & !(LINE_SIZE as u32 - 1),
        );
        self.registers.write_fields(
            entry(regs::MMU_SHADOW_ENTRY_0_CFG),
            regs::SHADOW_ENTRY_CFG_WR_ENA.value(Switch::Enable)
                | regs::SHADOW_ENTRY_CFG_RD_ENA.value(Switch::Enable)
                | regs::SHADOW_ENTRY_CFG_EXE_ENA.value(Switch::Enable)
                | regs::SHADOW_ENTRY_CFG_CACHED.value(Switch::Enable),
        );
        self.registers
            .set_bits(regs::MMU_SHADOW_COPY_MASK_0, 1 << index);
    }

    /// Writes back everything and turns the cache off.
    #[doc(alias = "FinalizeDataCache")]
    pub fn disable(&self) {
        if self.is_enabled() {
            self.maintain_all(MaintenanceOpcode::CleanInvalidWay);
            self.registers
                .write_fields(regs::CONFIG, regs::CONFIG_ENABLE_CACHE.value(false));
        }
    }

    #[doc(alias = "InvalidateEntireDataCache")]
    pub fn invalidate_all(&self) {
        if self.is_enabled() {
            self.maintain_all(MaintenanceOpcode::InvalidWay);
        }
    }

    #[doc(alias = "StoreEntireDataCache")]
    pub fn store_all(&self) {
        if self.is_enabled() {
            self.maintain_all(MaintenanceOpcode::CleanWay);
        }
    }

    #[doc(alias = "FlushEntireDataCache")]
    pub fn flush_all(&self) {
        if self.is_enabled() {
            self.maintain_all(MaintenanceOpcode::CleanInvalidWay);
        }
    }

    #[doc(alias = "DoEntireCacheOperation")]
    fn maintain_all(&self, opcode: MaintenanceOpcode) {
        self.maintain(None, 0xF, opcode);
    }

    fn maintain(&self, address: Option<u32>, ways: u32, opcode: MaintenanceOpcode) {
        self.registers.write_fields(
            regs::INT_CLEAR,
            regs::INT_CLEAR_MAINTENANCE_DONE.value(true),
        );
        if let Some(address) = address {
            self.registers.write(regs::MAINT_0, address);
        }
        self.registers.write_fields(
            regs::MAINT_2,
            regs::MAINT_2_WAY_BITMAP.value(ways) | regs::MAINT_2_OPCODE.value(opcode as u32),
        );
        while !self
            .registers
            .get(regs::INT_RAW_EVENT, regs::INT_RAW_EVENT_MAINTENANCE_DONE)
        {}
        let events = self.registers.read(regs::INT_RAW_EVENT);
        self.registers.write(regs::INT_CLEAR, events);
    }

    fn maintain_buffer(&self, buffer: &[u8], lines: MaintenanceOpcode, ways: MaintenanceOpcode) {
        if !self.is_enabled() {
            return;
        }
        if buffer.len() >= LARGE_BUFFER_SIZE {
            return self.maintain_all(ways);
        }
        let start = buffer.as_ptr().addr();
        for address in
            (start..(start + buffer.len()).next_multiple_of(LINE_SIZE)).step_by(LINE_SIZE)
        {
            self.maintain(Some(address as u32), 0, lines);
        }
    }
}

impl<R: Registers<AvpCache>> DataCache for BpmpCache<R> {
    fn store(&self, buffer: &[u8]) {
        self.maintain_buffer(
            buffer,
            MaintenanceOpcode::CleanPhy,
            MaintenanceOpcode::CleanWay,
        );
    }

    fn flush(&self, buffer: &[u8]) {
        self.maintain_buffer(
            buffer,
            MaintenanceOpcode::CleanInvalidPhy,
            MaintenanceOpcode::CleanInvalidWay,
        );
    }

    fn invalidate(&self, buffer: &mut [u8]) {
        self.maintain_buffer(
            buffer,
            MaintenanceOpcode::InvalidPhy,
            MaintenanceOpcode::InvalidWay,
        );
    }
}

#[cfg(test)]
mod tests {
    use ams_exo_mock::{Block, Bus};

    use super::*;

    fn cache() -> (Bus, BpmpCache<Block<AvpCache>>) {
        let bus = Bus::new();
        let registers = bus.block("cache");
        registers.preset(regs::INT_RAW_EVENT, 1);
        (bus, BpmpCache::new(registers))
    }

    #[test]
    fn turns_on_once() {
        let (bus, cache) = cache();
        cache.enable();
        let writes = bus.take_writes();
        assert_eq!(
            writes[..14],
            [
                ("cache", 0x0B0, 1),
                ("cache", 0x0A0, 0b1110),
                ("cache", 0x0AC, 0b1_0110),
                ("cache", 0x0A4, 0),
                ("cache", 0x400, 0x8000_0000),
                ("cache", 0x404, 0xFFFF_FFE0),
                ("cache", 0x408, 0xF),
                ("cache", 0x0A4, 1),
                ("cache", 0x410, 0x4000_0000),
                ("cache", 0x414, 0x4003_FFE0),
                ("cache", 0x418, 0xF),
                ("cache", 0x0A4, 3),
                ("cache", 0x0B0, 2),
                ("cache", 0x044, 1)
            ]
        );
        assert_eq!(writes[14], ("cache", 0x028, 0xF << 8 | 18));
        assert_eq!(writes[16], ("cache", 0x000, 0x4009));
        assert_eq!(writes.len(), 20);
        cache.enable();
        assert!(bus.take_writes().is_empty());
    }

    #[test]
    fn maintains_lines() {
        let (bus, cache) = cache();
        let mut buffer = [0; 0x41];
        cache.store(&buffer);
        cache.flush_all();
        assert!(bus.take_writes().is_empty());

        cache.enable();
        bus.take();
        cache.invalidate(&mut buffer);
        let lines = |writes: &[(&str, usize, u32)]| {
            let lines = writes.iter().filter(|write| write.1 == 0x020).count();
            (
                lines,
                writes.iter().find(|write| write.1 == 0x028).unwrap().2,
            )
        };
        let start = buffer.as_ptr().addr();
        let expected = ((start + 0x41).next_multiple_of(0x20) - start).div_ceil(0x20);
        assert_eq!(lines(&bus.take_writes()), (expected, 2));

        cache.store(&[0; LARGE_BUFFER_SIZE]);
        assert_eq!(lines(&bus.take_writes()), (0, 0xF << 8 | 17));
        cache.disable();
        assert_eq!(bus.take_writes()[3], ("cache", 0x000, 0));
    }
}
