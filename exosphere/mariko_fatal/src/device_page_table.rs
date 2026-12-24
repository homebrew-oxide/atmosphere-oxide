// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The addresses that devices use for their transfers.
//!
//! The memory controller translates them with tables. Those of the system that
//! crashed can have any content, so the program gives its devices new tables
//! that show nothing but its own buffers.

use core::fmt;

use ams_dd::DataCache;
use ams_reg::{Register, Registers};
use ams_tegra::mc::{self, Mc};

const PAGE_SIZE: u64 = 0x1000;
const LARGE_PAGE_SIZE: u64 = 4 << 20;
const ENTRY_COUNT: usize = 0x400;
const ENTRY_SIZE: usize = size_of::<u32>();

/// There are four directories, for 4 GiB each.
const ADDRESS_END: u64 = 1 << 34;

const IS_TABLE: u32 = 1 << 28;
/// Readable, writable and not secure.
const ACCESS: u32 = 1 << 31 | 1 << 30 | 1 << 29;

const PTC_FLUSH_ALL: u32 = 0;
const PTC_FLUSH_ADDRESS: u32 = 1;
/// The controller caches this many entries at once.
const PTC_LINE_ENTRIES: usize = 4;

const TLB_FLUSH_ALL: u32 = 0;
const TLB_FLUSH_SECTION: u32 = 2;
const TLB_FLUSH_MATCH_ASID: u32 = 1 << 31;

const fn entry(address: u64, flags: u32) -> u32 {
    ACCESS | flags | (address / PAGE_SIZE) as u32
}

/// A device that has its own address space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Client {
    #[doc(alias = "SdmmcAsid")]
    SdCard = 1,
    #[doc(alias = "DcAsid")]
    Display = 2,
}

impl Client {
    const fn asid(self) -> u32 {
        self as u32
    }

    const fn asid_register(self) -> Register<Mc> {
        match self {
            Self::SdCard => mc::SMMU_SDMMC1A_ASID,
            Self::Display => mc::SMMU_DC_ASID,
        }
    }
}

/// Memory for one table, with its address for the memory controller.
pub struct Table {
    entries: &'static mut [u32; ENTRY_COUNT],
    address: u64,
}

impl Table {
    /// # Safety
    ///
    /// `address` must be the physical address of `entries`.
    ///
    /// # Panics
    ///
    /// Panics if the table is not aligned to its size.
    pub const unsafe fn new(entries: &'static mut [u32; ENTRY_COUNT], address: u64) -> Self {
        assert!(address.is_multiple_of(PAGE_SIZE) && address < ADDRESS_END);
        Self { entries, address }
    }

    fn clear(&mut self, cache: &impl DataCache) {
        self.entries.fill(0);
        cache.flush(bytemuck::bytes_of(self.entries));
    }

    const fn entry_address(&self, index: usize) -> u64 {
        self.address + (index * ENTRY_SIZE) as u64
    }
}

impl fmt::Debug for Table {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Table({:#x})", self.address)
    }
}

/// Memory that a device may read and write.
#[derive(Debug)]
pub struct DeviceMemory {
    device_address: u64,
    address: u64,
    size: u64,
}

impl DeviceMemory {
    /// The device finds the memory at `device_address`.
    ///
    /// # Safety
    ///
    /// The memory at the physical address must only have buffers for transfers
    /// of the device.
    ///
    /// # Panics
    ///
    /// Panics if something is not a multiple of the page size.
    pub const unsafe fn new(device_address: u64, address: u64, size: u64) -> Self {
        assert!((device_address | address | size).is_multiple_of(PAGE_SIZE));
        assert!(device_address + size <= ADDRESS_END && address + size <= ADDRESS_END);
        Self {
            device_address,
            address,
            size,
        }
    }
}

/// The part of the memory controller that translates addresses of devices.
#[derive(Debug)]
pub struct DeviceMmu<R, C> {
    registers: R,
    cache: C,
}

impl<R: Registers<Mc>, C: DataCache> DeviceMmu<R, C> {
    pub const fn new(registers: R, cache: C) -> Self {
        Self { registers, cache }
    }

    /// Lets a device use a few pages, which must have the same entry in the
    /// directory.
    ///
    /// # Panics
    ///
    /// Panics if the memory has more than one entry there.
    #[doc(alias = "InitializeDevicePageTableForSdmmc1")]
    pub fn attach_pages(
        &self,
        client: Client,
        mut directory: Table,
        mut table: Table,
        memory: &DeviceMemory,
    ) {
        let first = (memory.device_address % LARGE_PAGE_SIZE / PAGE_SIZE) as usize;
        let count = (memory.size / PAGE_SIZE) as usize;
        let entries = table.entries.get_mut(first..first + count);
        assert!(entries.is_some() && count > 0);
        self.set_directory(client, &mut directory);

        table.clear(&self.cache);
        let table_entry = entry(table.address, IS_TABLE);
        self.set_directory_entry(client, &mut directory, memory.device_address, table_entry);

        for (index, page) in table.entries[first..first + count].iter_mut().enumerate() {
            // Upstream sets this flag for pages as well.
            *page = entry(memory.address + index as u64 * PAGE_SIZE, IS_TABLE);
        }
        let entries = &table.entries[first..first + count];
        self.cache.flush(bytemuck::cast_slice(entries));
        let first_line = first - first % PTC_LINE_ENTRIES;
        for index in (first_line..first + count).step_by(PTC_LINE_ENTRIES) {
            self.flush_entry(table.entry_address(index));
        }
        self.flush_section(client, memory.device_address);
        self.synchronize();
    }

    /// Lets a device use memory that consists of large pages.
    ///
    /// # Panics
    ///
    /// Panics if it does not.
    #[doc(alias = "InitializeDevicePageTableForDc")]
    pub fn attach_large_pages(&self, client: Client, mut directory: Table, memory: &DeviceMemory) {
        let DeviceMemory {
            device_address,
            address,
            size,
        } = *memory;
        assert!((device_address | address | size).is_multiple_of(LARGE_PAGE_SIZE));
        self.set_directory(client, &mut directory);
        for offset in (0..size).step_by(LARGE_PAGE_SIZE as usize) {
            let page = entry(address + offset, 0);
            self.set_directory_entry(client, &mut directory, device_address + offset, page);
        }
    }

    /// Gives a device an address space with nothing in it.
    #[doc(alias = "SetTable")]
    fn set_directory(&self, client: Client, directory: &mut Table) {
        let asid = client.asid();
        // All four directories are the same.
        let enable = (1 << 31) | (asid * 0x0101_0101);
        self.registers.write(client.asid_register(), enable);
        self.synchronize();
        self.registers.write(mc::SMMU_PTC_FLUSH_0, PTC_FLUSH_ALL);
        self.registers.write(mc::SMMU_TLB_FLUSH, TLB_FLUSH_ALL);
        self.synchronize();

        directory.clear(&self.cache);
        self.registers.write(mc::SMMU_PTB_ASID, asid);
        self.registers
            .write(mc::SMMU_PTB_DATA, entry(directory.address, 0));
        self.synchronize();
        self.registers.write(mc::SMMU_PTC_FLUSH_0, PTC_FLUSH_ALL);
        self.registers.write(
            mc::SMMU_TLB_FLUSH,
            TLB_FLUSH_MATCH_ASID | asid << 24 | TLB_FLUSH_ALL,
        );
        self.synchronize();
    }

    fn set_directory_entry(
        &self,
        client: Client,
        directory: &mut Table,
        device_address: u64,
        value: u32,
    ) {
        let index = (device_address / LARGE_PAGE_SIZE) as usize % ENTRY_COUNT;
        directory.entries[index] = value;
        self.cache
            .flush(bytemuck::bytes_of(&directory.entries[index]));
        self.flush_entry(directory.entry_address(index));
        self.flush_section(client, device_address);
        self.synchronize();
    }

    /// Drops the entry at a physical address from the cache of the controller.
    #[doc(alias = "InvalidatePtc")]
    fn flush_entry(&self, address: u64) {
        self.registers
            .write(mc::SMMU_PTC_FLUSH_1, (address >> 32) as u32);
        self.registers.write(
            mc::SMMU_PTC_FLUSH_0,
            address as u32 & !0xF | PTC_FLUSH_ADDRESS,
        );
    }

    #[doc(alias = "InvalidateTlbSection")]
    fn flush_section(&self, client: Client, device_address: u64) {
        let section = device_address as u32 & !(LARGE_PAGE_SIZE as u32 - 1);
        let page = section / PAGE_SIZE as u32;
        self.registers.write(
            mc::SMMU_TLB_FLUSH,
            TLB_FLUSH_MATCH_ASID | client.asid() << 24 | page | TLB_FLUSH_SECTION,
        );
    }

    /// Waits until the controller has seen all writes.
    #[doc(alias = "SmmuSynchronizationBarrier")]
    fn synchronize(&self) {
        self.registers.read(mc::SMMU_CONFIG);
    }
}

#[cfg(test)]
mod tests {
    use ams_exo_mock::Bus;

    use super::*;
    use crate::testing::NoCache;

    fn table(address: u64) -> Table {
        // SAFETY: There is no memory controller in tests.
        unsafe { Table::new(Box::leak(Box::new([0xCC; ENTRY_COUNT])), address) }
    }

    fn memory(device_address: u64, address: u64, size: u64) -> DeviceMemory {
        // SAFETY: As above.
        unsafe { DeviceMemory::new(device_address, address, size) }
    }

    /// Returns a second view of the entries, for the time after the tables
    /// belong to the devices.
    fn entries(table: &Table) -> *const [u32; ENTRY_COUNT] {
        &raw const *table.entries
    }

    fn set_entries(table: *const [u32; ENTRY_COUNT]) -> Vec<(usize, u32)> {
        // SAFETY: The table is never freed, and nothing changes it any more.
        let entries = unsafe { *table };
        let entries = entries.into_iter().enumerate();
        entries.filter(|(_, entry)| *entry != 0).collect()
    }

    fn writes(run: impl FnOnce(&DeviceMmu<ams_exo_mock::Block<Mc>, NoCache>)) -> Vec<(usize, u32)> {
        let bus = Bus::new();
        run(&DeviceMmu::new(bus.block("mc"), NoCache));
        let writes = bus.take_writes().into_iter();
        writes.map(|(_, offset, value)| (offset, value)).collect()
    }

    #[test]
    fn shows_pages_to_the_sd_card() {
        let (directory, pages) = (table(0x8001_E000), table(0x8001_F000));
        let (directory_view, pages_view) = (entries(&directory), entries(&pages));
        let buffers = memory(0x1_F010_0000, 0x8001_0000, 0xC000);
        let writes = writes(|mmu| mmu.attach_pages(Client::SdCard, directory, pages, &buffers));
        let expected = [
            (0xA94, 0x8101_0101),
            (0x034, 0),
            (0x030, 0),
            (0x01C, 1),
            (0x020, 0xE008_001E),
            (0x034, 0),
            (0x030, 0x8100_0000),
            // The entry in the directory.
            (0x9B8, 0),
            (0x034, 0x8001_EF01),
            (0x030, 0x810F_0002),
            // The pages.
            (0x9B8, 0),
            (0x034, 0x8001_F401),
            (0x9B8, 0),
            (0x034, 0x8001_F411),
            (0x9B8, 0),
            (0x034, 0x8001_F421),
            (0x030, 0x810F_0002),
        ];
        assert_eq!(writes, expected);
        assert_eq!(set_entries(directory_view), [(0x3C0, 0xF008_001F)]);
        let pages = (0..12).map(|index| (0x100 + index, 0xF008_0010 + index as u32));
        assert_eq!(set_entries(pages_view), pages.collect::<Vec<_>>());
    }

    #[test]
    fn shows_large_pages_to_the_display() {
        let directory = table(0x8001_C000);
        let directory_view = entries(&directory);
        let buffer = memory(0xC000_0000, 0xC000_0000, 0x40_0000);
        let writes = writes(|mmu| mmu.attach_large_pages(Client::Display, directory, &buffer));
        let expected = [
            (0x240, 0x8202_0202),
            (0x034, 0),
            (0x030, 0),
            (0x01C, 2),
            (0x020, 0xE008_001C),
            (0x034, 0),
            (0x030, 0x8200_0000),
            (0x9B8, 0),
            (0x034, 0x8001_CC01),
            (0x030, 0x820C_0002),
        ];
        assert_eq!(writes, expected);
        assert_eq!(set_entries(directory_view), [(0x300, 0xE00C_0000)]);
    }

    #[test]
    fn addresses_have_34_bits() {
        let writes = writes(|mmu| mmu.flush_entry(0x3_0000_0010));
        assert_eq!(writes, [(0x9B8, 3), (0x034, 0x11)]);
        assert_eq!(entry(0x3_FFFF_F000, 0), 0xE03F_FFFF);
    }

    #[test]
    #[should_panic(expected = "is_some")]
    fn refuses_pages_of_two_directory_entries() {
        let buffers = memory(0x3F_F000, 0, 0x2000);
        writes(|mmu| mmu.attach_pages(Client::SdCard, table(0), table(0x1000), &buffers));
    }

    #[test]
    #[should_panic(expected = "LARGE_PAGE_SIZE")]
    fn refuses_parts_of_large_pages() {
        let buffer = memory(0x40_0000, 0x1000, 0x40_0000);
        writes(|mmu| mmu.attach_large_pages(Client::Display, table(0), &buffer));
    }
}
