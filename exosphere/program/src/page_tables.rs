// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Changes of the page tables after the start.
//!
//! The caller has to tell the cores about a change before it counts.

use core::sync::atomic::{AtomicU64, Ordering};

use ams_exo_boot::layout::{
    DRAM, DRAM_FOR_MARIKO_PROGRAM, MemoryRegion, PHYSICAL, PHYSICAL_IRAM_BOOT_CODE,
    PHYSICAL_IRAM_L2, PHYSICAL_TZRAM, PHYSICAL_TZRAM_L2, PHYSICAL_TZRAM_L2L3_PAGE_TABLE,
    VIRTUAL_TZRAM_BOOT_CODE, VIRTUAL_TZRAM_MARIKO_PROGRAM,
};
use ams_exo_boot::page_table::{
    Attributes, L1_ENTRY_SIZE, PAGE_SIZE, l1_block_entry, l1_index, l2_index, l3_index, page_entry,
    table_entry,
};

use crate::mapping::Window;

/// The page tables in the TZRAM. A core that wakes changes them while others
/// use them, but each entry has only one user at a time.
#[derive(Clone, Copy, Debug)]
pub struct PageTables<'a> {
    l1: &'a [AtomicU64; 8],
    l2_l3: &'a [AtomicU64; 512],
}

fn addresses(region: MemoryRegion, step: u64) -> impl Iterator<Item = u64> {
    (region.start()..region.end()).step_by(step as usize)
}

impl<'a> PageTables<'a> {
    pub const fn new(l1: &'a [AtomicU64; 8], l2_l3: &'a [AtomicU64; 512]) -> Self {
        Self { l1, l2_l3 }
    }

    fn set_l1(&self, address: u64, entry: u64) {
        self.l1[l1_index(address)].store(entry, Ordering::Relaxed);
    }

    fn set_l2(&self, address: u64, entry: u64) {
        self.l2_l3[l2_index(address)].store(entry, Ordering::Relaxed);
    }

    fn set_page(&self, address: u64, entry: u64) {
        self.l2_l3[l3_index(address)].store(entry, Ordering::Relaxed);
    }

    #[doc(alias = "InvalidateL3Entries")]
    fn unmap_pages(&self, region: MemoryRegion) {
        addresses(region, PAGE_SIZE).for_each(|address| self.set_page(address, 0));
    }

    /// Maps the TZRAM at its physical address, for a core that turns its
    /// address translation on.
    #[doc(alias = "AddPhysicalTzramIdentityMapping")]
    pub fn map_physical_tzram(&self) {
        for address in addresses(PHYSICAL_TZRAM, PAGE_SIZE) {
            self.set_page(address, page_entry(address, Attributes::SECURE_RW_CODE));
        }
        let table = table_entry(PHYSICAL_TZRAM_L2L3_PAGE_TABLE.start());
        self.set_l2(PHYSICAL_TZRAM_L2.start(), table);
        self.set_l1(PHYSICAL.start(), table);
    }

    /// Returns the entries that
    /// [`map_physical_tzram`](Self::map_physical_tzram) changes.
    pub fn physical_tzram_entries(&self) -> [&'a [AtomicU64]; 3] {
        let first_page = l3_index(PHYSICAL_TZRAM.start());
        let page_count = (PHYSICAL_TZRAM.size() / PAGE_SIZE) as usize;
        [
            &self.l2_l3[first_page..][..page_count],
            &self.l2_l3[l2_index(PHYSICAL_TZRAM_L2.start())..][..1],
            &self.l1[l1_index(PHYSICAL.start())..][..1],
        ]
    }

    #[doc(alias = "UnmapTzram")]
    pub fn unmap_physical_tzram(&self) {
        self.unmap_pages(PHYSICAL_TZRAM);
        self.set_l2(PHYSICAL_TZRAM_L2.start(), 0);
        self.set_l1(PHYSICAL.start(), 0);
    }

    /// Removes all physical addresses except those of DRAM.
    #[doc(alias = "UnmapPhysicalIdentityMapping")]
    pub fn unmap_physical(&self) {
        self.unmap_pages(PHYSICAL_IRAM_BOOT_CODE);
        self.set_l2(PHYSICAL_IRAM_L2.start(), 0);
        self.unmap_physical_tzram();
    }

    #[doc(alias = "UnmapDram")]
    pub fn unmap_dram(&self) {
        addresses(DRAM, L1_ENTRY_SIZE).for_each(|address| self.set_l1(address, 0));
    }

    /// Removes the program that shows fatal errors. Erista has no memory for
    /// it.
    pub fn unmap_fatal_program(&self) {
        self.unmap_pages(VIRTUAL_TZRAM_MARIKO_PROGRAM);
    }

    #[doc(alias = "UnmapBootCode")]
    pub fn unmap_boot_code(&self) {
        self.unmap_pages(VIRTUAL_TZRAM_BOOT_CODE);
    }

    /// Maps the memory that the program for fatal errors needs for the screen.
    #[doc(alias = "MapDramForMarikoProgram")]
    pub fn map_dram_for_fatal_program(&self) {
        for address in addresses(DRAM_FOR_MARIKO_PROGRAM, L1_ENTRY_SIZE) {
            let entry = l1_block_entry(address, Attributes::NON_SECURE_RW_DATA);
            self.set_l1(address, entry);
        }
    }

    /// Lets a window show a page of physical memory.
    pub fn open_window(&self, window: Window, physical: u64) {
        let entry = page_entry(physical, window.attributes());
        self.set_page(window.region().start(), entry);
    }

    pub fn close_window(&self, window: Window) {
        self.set_page(window.region().start(), 0);
    }
}

#[cfg(test)]
mod tests {
    use ams_exo_boot::layout::{VIRTUAL_TZRAM_PROGRAM, VIRTUAL_TZRAM_VOLATILE_DATA};
    use ams_exo_boot::page_table::map_monitor;

    use super::*;

    struct Tables([AtomicU64; 8], [AtomicU64; 512]);

    impl Tables {
        fn at_boot() -> Self {
            let (mut l1, mut l2_l3) = ([0; 8], [0; 512]);
            map_monitor(&mut l1, &mut l2_l3);
            Self(l1.map(AtomicU64::new), l2_l3.map(AtomicU64::new))
        }

        fn tables(&self) -> PageTables<'_> {
            PageTables::new(&self.0, &self.1)
        }

        /// Looks up an address as the processor does. Returns the physical
        /// address.
        fn translate(&self, address: u64) -> Option<u64> {
            const ADDRESS: u64 = 0xF_FFFF_F000;
            let load = |entry: &AtomicU64| entry.load(Ordering::Relaxed);
            let l1 = load(&self.0[l1_index(address)]);
            if l1 & 3 == 1 {
                return Some((l1 & ADDRESS & !(L1_ENTRY_SIZE - 1)) + address % L1_ENTRY_SIZE);
            }
            let l2 = load(&self.1[l2_index(address)]);
            let page = load(&self.1[l3_index(address)]);
            let is_valid = [l1, l2, page].iter().all(|entry| entry & 3 == 3);
            is_valid.then_some((page & ADDRESS) + address % PAGE_SIZE)
        }

        fn entries(&self) -> Vec<u64> {
            let entries = self.0.iter().chain(&self.1);
            entries.map(|entry| entry.load(Ordering::Relaxed)).collect()
        }
    }

    #[test]
    fn keeps_only_the_monitor_after_the_boot() {
        let memory = Tables::at_boot();
        let tables = memory.tables();
        tables.unmap_physical();
        assert_eq!(memory.translate(PHYSICAL_TZRAM.start()), None);
        assert_eq!(memory.translate(PHYSICAL_IRAM_BOOT_CODE.start()), None);
        assert_eq!(memory.translate(DRAM.start() + 5), Some(DRAM.start() + 5));
        tables.unmap_dram();
        assert_eq!(memory.translate(DRAM.start()), None);
        assert_eq!(memory.translate(DRAM.end() - 1), None);
        tables.unmap_fatal_program();
        let fatal_program = VIRTUAL_TZRAM_MARIKO_PROGRAM;
        assert_eq!(memory.translate(fatal_program.start()), None);
        assert_eq!(memory.translate(fatal_program.end() - 1), None);
        tables.unmap_boot_code();
        assert_eq!(memory.translate(VIRTUAL_TZRAM_BOOT_CODE.start()), None);
        assert_eq!(memory.translate(VIRTUAL_TZRAM_BOOT_CODE.end() - 1), None);

        let program = VIRTUAL_TZRAM_PROGRAM.start() + 0x1234;
        assert_eq!(memory.translate(program), Some(0x7C01_3234));
        let data = VIRTUAL_TZRAM_VOLATILE_DATA.start();
        assert_eq!(memory.translate(data), Some(0x7C01_0000));
    }

    #[test]
    fn cores_wake_with_the_physical_addresses() {
        let memory = Tables::at_boot();
        let tables = memory.tables();
        tables.unmap_physical();
        let before = memory.entries();
        tables.map_physical_tzram();
        assert_eq!(memory.translate(0x7C01_2800), Some(0x7C01_2800));
        assert_eq!(memory.translate(0x7C01_FFFF), Some(0x7C01_FFFF));
        assert_eq!(memory.translate(0x4003_2000), None);

        let changed = memory.entries();
        let changed = changed.iter().zip(&before).filter(|(new, old)| new != old);
        let known = tables.physical_tzram_entries().into_iter().flatten();
        assert_eq!(changed.count(), known.clone().count());
        assert!(
            known
                .clone()
                .all(|entry| entry.load(Ordering::Relaxed) != 0)
        );

        tables.unmap_physical_tzram();
        assert!(
            known
                .clone()
                .all(|entry| entry.load(Ordering::Relaxed) == 0)
        );
        assert_eq!(memory.entries(), before);
    }

    #[test]
    fn windows_show_one_page() {
        let memory = Tables::at_boot();
        let tables = memory.tables();
        for window in [Window::User, Window::AtmosphereUser, Window::AtmosphereIram] {
            let address = window.region().start();
            tables.open_window(window, 0x1_2345_6000);
            assert_eq!(memory.translate(address + 0x789), Some(0x1_2345_6789));
            assert_eq!(memory.translate(address + 0x1000), None);
            tables.close_window(window);
            assert_eq!(memory.translate(address), None);
        }
    }

    #[test]
    fn the_fatal_program_gets_its_dram_back() {
        let memory = Tables::at_boot();
        let tables = memory.tables();
        tables.unmap_dram();
        tables.map_dram_for_fatal_program();
        assert_eq!(memory.translate(0xC000_0000), Some(0xC000_0000));
        assert_eq!(memory.translate(0xBFFF_FFFF), None);
    }
}
