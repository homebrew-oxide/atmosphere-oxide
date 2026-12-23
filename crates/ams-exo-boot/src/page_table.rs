// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The page tables of the secure monitor.
//!
//! The monitor runs at EL3 with pages of 4 KiB. To save memory, one table is
//! both the L2 table and the L3 table for all regions with pages. So each page
//! needs an index that no other page or L2 entry has.

use bitflags::bitflags;

use crate::layout::{self, MemoryRegion};

#[doc(alias = "L1EntryShift")]
const L1_ENTRY_SHIFT: u32 = 30;
#[doc(alias = "L2EntryShift")]
const L2_ENTRY_SHIFT: u32 = 21;
#[doc(alias = "L3EntryShift")]
const L3_ENTRY_SHIFT: u32 = 12;

#[doc(alias = "L1EntrySize")]
pub const L1_ENTRY_SIZE: u64 = 1 << L1_ENTRY_SHIFT;
#[doc(alias = "L2EntrySize")]
pub const L2_ENTRY_SIZE: u64 = 1 << L2_ENTRY_SHIFT;
#[doc(alias = "PageSize")]
#[doc(alias = "L3EntrySize")]
pub const PAGE_SIZE: u64 = 1 << L3_ENTRY_SHIFT;

const ENTRY_COUNT: usize = 512;
const ADDRESS_MASK: u64 = 0x0000_FFFF_FFFF_F000;

/// The part of the L1 table that the address space of the monitor needs.
pub type L1Table = [u64; 8];
/// A table with entries for both levels.
pub type L2L3Table = [u64; ENTRY_COUNT];

const _: () = {
    assert!(size_of::<L1Table>() as u64 == layout::PHYSICAL_TZRAM_L1_PAGE_TABLE.size());
    assert!(size_of::<L2L3Table>() as u64 == layout::PHYSICAL_TZRAM_L2L3_PAGE_TABLE.size());
};

/// The index of normal memory in the memory attribute register.
#[doc(alias = "MemoryAttributeIndexNormal")]
pub const ATTRIBUTE_INDEX_NORMAL: u64 = 0;
/// The index of device memory in the memory attribute register.
#[doc(alias = "MemoryAttributeIndexDevice")]
pub const ATTRIBUTE_INDEX_DEVICE: u64 = 1;
/// The memory attribute register for these two indices: write-back memory, and
/// devices that may answer writes early (nGnRE).
#[doc(alias = "MemoryRegionAttributes_Normal")]
#[doc(alias = "MemoryRegionAttributes_Device")]
pub const MEMORY_ATTRIBUTES: u64 =
    0xFF << (8 * ATTRIBUTE_INDEX_NORMAL) | 0x04 << (8 * ATTRIBUTE_INDEX_DEVICE);

bitflags! {
    /// What a block or a page allows.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    #[doc(alias = "PageTableMappingAttribute")]
    pub struct Attributes: u64 {
        const DEVICE = ATTRIBUTE_INDEX_DEVICE << 2;
        const NON_SECURE = 1 << 5;
        const EL1_ALLOWED = 1 << 6;
        const READ_ONLY = 1 << 7;
        const OUTER_SHAREABLE = 2 << 8;
        const INNER_SHAREABLE = 3 << 8;
        const ACCESSED = 1 << 10;
        const NON_GLOBAL = 1 << 11;
        const CONTIGUOUS = 1 << 52;
        const PRIVILEGED_EXECUTE_NEVER = 1 << 53;
        const EXECUTE_NEVER = 1 << 54;

        #[doc(alias = "MappingAttributesEl3SecureRwCode")]
        const SECURE_RW_CODE = Self::INNER_SHAREABLE.bits();
        #[doc(alias = "MappingAttributesEl3SecureRoCode")]
        const SECURE_RO_CODE = Self::SECURE_RW_CODE.bits() | Self::READ_ONLY.bits();
        #[doc(alias = "MappingAttributesEl3SecureRwData")]
        const SECURE_RW_DATA = Self::SECURE_RW_CODE.bits() | Self::EXECUTE_NEVER.bits();
        #[doc(alias = "MappingAttributesEl3SecureRoData")]
        const SECURE_RO_DATA = Self::SECURE_RW_DATA.bits() | Self::READ_ONLY.bits();
        #[doc(alias = "MappingAttributesEl3NonSecureRwData")]
        const NON_SECURE_RW_DATA = Self::SECURE_RW_DATA.bits() | Self::NON_SECURE.bits();
        #[doc(alias = "MappingAttributesEl3SecureDevice")]
        const SECURE_DEVICE = Self::SECURE_RW_DATA.bits() | Self::DEVICE.bits();
        #[doc(alias = "MappingAttributesEl3NonSecureDevice")]
        const NON_SECURE_DEVICE = Self::NON_SECURE_RW_DATA.bits() | Self::DEVICE.bits();
    }
}

const VALID: u64 = 1 << 0;
const TABLE_OR_PAGE: u64 = 1 << 1;

const fn index(address: u64, shift: u32) -> usize {
    (address >> shift) as usize % ENTRY_COUNT
}

/// # Panics
///
/// Panics if the entry is in use, which means that two regions collide.
const fn set_entry(table: &mut [u64], index: usize, value: u64) {
    assert!(table[index] == 0, "page table entry is in use");
    table[index] = value;
}

/// Lets an L1 entry point to the next table.
#[doc(alias = "SetL1TableEntry")]
pub const fn set_l1_table(l1: &mut L1Table, address: u64, table: u64) {
    let value = table & ADDRESS_MASK | TABLE_OR_PAGE | VALID;
    set_entry(l1, index(address, L1_ENTRY_SHIFT), value);
}

/// Lets an L2 entry point to the next table.
#[doc(alias = "SetL2TableEntry")]
pub const fn set_l2_table(l2: &mut L2L3Table, address: u64, table: u64) {
    let value = table & ADDRESS_MASK | TABLE_OR_PAGE | VALID;
    set_entry(l2, index(address, L2_ENTRY_SHIFT), value);
}

/// Maps a region with blocks of 1 GiB.
#[doc(alias = "SetL1BlockEntry")]
pub const fn map_l1_blocks(
    l1: &mut L1Table,
    address: u64,
    physical: &MemoryRegion,
    attributes: Attributes,
) {
    let mut offset = 0;
    while offset < physical.size() {
        let flags = attributes.bits() | Attributes::ACCESSED.bits() | VALID;
        let value = (physical.start() + offset) & !(L1_ENTRY_SIZE - 1) | flags;
        set_entry(l1, index(address + offset, L1_ENTRY_SHIFT), value);
        offset += L1_ENTRY_SIZE;
    }
}

/// Maps a region with pages.
#[doc(alias = "SetL3BlockEntry")]
pub const fn map_pages(
    l3: &mut L2L3Table,
    address: u64,
    physical: &MemoryRegion,
    attributes: Attributes,
) {
    let mut offset = 0;
    while offset < physical.size() {
        let flags = attributes.bits() | Attributes::ACCESSED.bits() | TABLE_OR_PAGE | VALID;
        let value = (physical.start() + offset) & ADDRESS_MASK | flags;
        set_entry(l3, index(address + offset, L3_ENTRY_SHIFT), value);
        offset += PAGE_SIZE;
    }
}

/// Removes the L1 entries of a region.
#[doc(alias = "InvalidateL1Entries")]
pub const fn unmap_l1_blocks(l1: &mut L1Table, region: &MemoryRegion) {
    let mut address = region.start();
    while address < region.end() {
        l1[index(address, L1_ENTRY_SHIFT)] = 0;
        address += L1_ENTRY_SIZE;
    }
}

/// Removes the L2 entries of a region.
#[doc(alias = "InvalidateL2Entries")]
pub const fn unmap_l2_blocks(l2: &mut L2L3Table, region: &MemoryRegion) {
    let mut address = region.start();
    while address < region.end() {
        l2[index(address, L2_ENTRY_SHIFT)] = 0;
        address += L2_ENTRY_SIZE;
    }
}

/// Removes the pages of a region.
#[doc(alias = "InvalidateL3Entries")]
pub const fn unmap_pages(l3: &mut L2L3Table, region: &MemoryRegion) {
    let mut address = region.start();
    while address < region.end() {
        l3[index(address, L3_ENTRY_SHIFT)] = 0;
        address += PAGE_SIZE;
    }
}

/// Fills empty tables with everything that the monitor needs while it boots.
///
/// The tables must end up at their places in the memory layout.
///
/// # Panics
///
/// Panics if the tables are not empty.
#[doc(alias = "MakePageTable")]
pub const fn map_monitor(l1: &mut L1Table, l2_l3: &mut L2L3Table) {
    use layout::*;

    let table = PHYSICAL_TZRAM_L2L3_PAGE_TABLE.start();
    set_l1_table(l1, PHYSICAL.start(), table);
    map_l1_blocks(l1, DRAM.start(), &DRAM, Attributes::NON_SECURE_RW_DATA);
    set_l1_table(l1, VIRTUAL.start(), table);

    set_l2_table(l2_l3, VIRTUAL_L2.start(), table);
    set_l2_table(l2_l3, PHYSICAL_IRAM_L2.start(), table);
    set_l2_table(l2_l3, PHYSICAL_TZRAM_L2.start(), table);

    let page_of_l1_table = MemoryRegion::new(
        PHYSICAL_TZRAM_L1_PAGE_TABLE.start() & !(PAGE_SIZE - 1),
        PAGE_SIZE,
    );
    let end_of_iram = MemoryRegion::new(PHYSICAL_IRAM.end() - 0x8000, 0x8000);
    let regions: &[(u64, MemoryRegion, Attributes)] = &[
        (
            PHYSICAL_TZRAM.start(),
            PHYSICAL_TZRAM,
            Attributes::SECURE_RW_CODE,
        ),
        (
            PHYSICAL_IRAM_BOOT_CODE.start(),
            PHYSICAL_IRAM_BOOT_CODE,
            Attributes::SECURE_RW_CODE,
        ),
        (
            VIRTUAL_DEBUG_CODE.start(),
            PHYSICAL_DEBUG_CODE,
            Attributes::SECURE_RW_CODE,
        ),
        (
            VIRTUAL_DRAM_DEBUG_DATA_STORE.start(),
            PHYSICAL_DRAM_DEBUG_DATA_STORE,
            Attributes::NON_SECURE_RW_DATA,
        ),
        (
            VIRTUAL_IRAM_SC7_WORK.start(),
            PHYSICAL_IRAM_SC7_WORK,
            Attributes::NON_SECURE_DEVICE,
        ),
        (
            VIRTUAL_IRAM_SC7_FIRMWARE.start(),
            PHYSICAL_IRAM_SC7_FIRMWARE,
            Attributes::NON_SECURE_DEVICE,
        ),
        // For whoever debugs the monitor.
        (
            VIRTUAL_DEBUG.start(),
            end_of_iram,
            Attributes::SECURE_DEVICE,
        ),
        (
            VIRTUAL_TZRAM_READ_ONLY_ALIAS.start(),
            PHYSICAL_TZRAM_READ_ONLY_ALIAS,
            Attributes::SECURE_RO_DATA,
        ),
        (
            VIRTUAL_DRAM_SECURE_DATA_STORE.start(),
            PHYSICAL_DRAM_SECURE_DATA_STORE,
            Attributes::NON_SECURE_DEVICE,
        ),
        (
            VIRTUAL_TZRAM_PROGRAM.start(),
            PHYSICAL_TZRAM_PROGRAM,
            Attributes::SECURE_RW_CODE,
        ),
        (
            VIRTUAL_TZRAM_MARIKO_PROGRAM.start(),
            PHYSICAL_TZRAM_MARIKO_PROGRAM,
            Attributes::SECURE_RW_CODE,
        ),
        (
            VIRTUAL_TZRAM_MARIKO_PROGRAM_STACK.start(),
            PHYSICAL_TZRAM_MARIKO_PROGRAM_STACK,
            Attributes::SECURE_RW_DATA,
        ),
        (
            VIRTUAL_TZRAM_BOOT_CODE.start(),
            PHYSICAL_TZRAM_BOOT_CODE,
            Attributes::SECURE_RW_CODE,
        ),
        (
            VIRTUAL_TZRAM_VOLATILE_DATA.start(),
            PHYSICAL_TZRAM_VOLATILE_DATA,
            Attributes::SECURE_RW_DATA,
        ),
        (
            VIRTUAL_TZRAM_VOLATILE_STACK.start(),
            PHYSICAL_TZRAM_VOLATILE_STACK,
            Attributes::SECURE_RW_DATA,
        ),
        (
            VIRTUAL_TZRAM_CONFIGURATION_DATA.start(),
            PHYSICAL_TZRAM_CONFIGURATION_DATA,
            Attributes::SECURE_RW_DATA,
        ),
        (
            VIRTUAL_TZRAM_L1_PAGE_TABLE.start() & !(PAGE_SIZE - 1),
            page_of_l1_table,
            Attributes::SECURE_RW_DATA,
        ),
        (
            VIRTUAL_TZRAM_L2L3_PAGE_TABLE.start(),
            PHYSICAL_TZRAM_L2L3_PAGE_TABLE,
            Attributes::SECURE_RW_DATA,
        ),
    ];
    let mut index = 0;
    while index < regions.len() {
        let (address, physical, attributes) = &regions[index];
        map_pages(l2_l3, *address, physical, *attributes);
        index += 1;
    }

    let mut index = 0;
    while index < DEVICES.len() {
        let device = &DEVICES[index];
        let attributes = if device.is_secure {
            Attributes::SECURE_DEVICE
        } else {
            Attributes::NON_SECURE_DEVICE
        };
        map_pages(l2_l3, device.virtual_start, &device.physical, attributes);
        index += 1;
    }
}

// The build fails if two regions of the layout collide.
const _: () = map_monitor(&mut [0; 8], &mut [0; ENTRY_COUNT]);

#[cfg(test)]
mod tests {
    use super::*;
    use layout::*;

    const L2_L3: u64 = PHYSICAL_TZRAM_L2L3_PAGE_TABLE.start();

    /// Looks up an address as the processor does. Returns the physical address
    /// and the attributes.
    fn translate(l1: &L1Table, l2_l3: &L2L3Table, address: u64) -> Option<(u64, u64)> {
        let mut entry = *l1.get((address >> L1_ENTRY_SHIFT) as usize)?;
        let mut shift = L1_ENTRY_SHIFT;
        while shift > L3_ENTRY_SHIFT && entry & 3 == 3 {
            assert_eq!(entry & ADDRESS_MASK, L2_L3);
            shift -= 9;
            entry = l2_l3[index(address, shift)];
        }
        let expected_type = if shift == L3_ENTRY_SHIFT { 3 } else { 1 };
        if entry & 3 != expected_type {
            return None;
        }
        let offset_mask = (1 << shift) - 1;
        let physical = entry & ADDRESS_MASK & !offset_mask | address & offset_mask;
        Some((physical, entry & !ADDRESS_MASK & !3))
    }

    fn monitor_tables() -> (L1Table, L2L3Table) {
        let (mut l1, mut l2_l3) = ([0; 8], [0; ENTRY_COUNT]);
        map_monitor(&mut l1, &mut l2_l3);
        (l1, l2_l3)
    }

    #[test]
    fn attributes_match_upstream() {
        assert_eq!(MEMORY_ATTRIBUTES, 0x04FF);
        assert_eq!(Attributes::SECURE_RW_CODE.bits(), 0x300);
        assert_eq!(Attributes::SECURE_RO_CODE.bits(), 0x380);
        assert_eq!(Attributes::SECURE_RO_DATA.bits(), 0x0040_0000_0000_0380);
        assert_eq!(Attributes::NON_SECURE_RW_DATA.bits(), 0x0040_0000_0000_0320);
        assert_eq!(Attributes::SECURE_DEVICE.bits(), 0x0040_0000_0000_0304);
        assert_eq!(Attributes::NON_SECURE_DEVICE.bits(), 0x0040_0000_0000_0324);
    }

    #[test]
    fn maps_the_monitor() {
        let (l1, l2_l3) = monitor_tables();
        let look_up = |address| translate(&l1, &l2_l3, address);
        let with_access = |attributes: Attributes| (attributes | Attributes::ACCESSED).bits();
        for (address, physical, attributes) in [
            (0x1_F00C_0800, 0x7C01_2800, Attributes::SECURE_RW_CODE),
            (0x1_F01F_6010, 0x7C01_0010, Attributes::SECURE_RW_DATA),
            (0x1_F01F_A000, 0x7C01_E000, Attributes::SECURE_RW_DATA),
            (0x1_F01F_CFC0, 0x7C01_EFC0, Attributes::SECURE_RW_DATA),
            (0x1_F00A_0000, 0x7C01_0000, Attributes::SECURE_RO_DATA),
            (0x4003_2000, 0x4003_2000, Attributes::SECURE_RW_CODE),
            (0x7C01_F008, 0x7C01_F008, Attributes::SECURE_RW_CODE),
            (0x8123_4567, 0x8123_4567, Attributes::NON_SECURE_RW_DATA),
            (0xFFFF_FFFF, 0xFFFF_FFFF, Attributes::NON_SECURE_RW_DATA),
        ] {
            let expected = Some((physical, with_access(attributes)));
            assert_eq!(look_up(address), expected, "{address:#x}");
        }
        for device in DEVICES {
            let attributes = match device.is_secure {
                true => Attributes::SECURE_DEVICE,
                false => Attributes::NON_SECURE_DEVICE,
            };
            for offset in [0, device.physical.size() - 4] {
                let expected = (device.physical.start() + offset, with_access(attributes));
                assert_eq!(look_up(device.virtual_start + offset), Some(expected));
            }
            assert_eq!(look_up(device.virtual_start - 4), None);
        }
        for address in [
            0,
            0x1_0000_0000,
            0x1_F01F_0000,
            0x1_F01F_2000,
            0x1_F01F_4000,
        ] {
            assert_eq!(look_up(address), None, "{address:#x}");
        }
    }

    #[test]
    fn removes_mappings() {
        let (mut l1, mut l2_l3) = monitor_tables();
        unmap_l1_blocks(&mut l1, &DRAM);
        unmap_pages(&mut l2_l3, &PHYSICAL_TZRAM);
        assert_eq!(translate(&l1, &l2_l3, DRAM.start()), None);
        assert_eq!(translate(&l1, &l2_l3, PHYSICAL_TZRAM.start()), None);
        let program = translate(&l1, &l2_l3, VIRTUAL_TZRAM_PROGRAM.start());
        assert_eq!(program.unwrap().0, PHYSICAL_TZRAM_PROGRAM.start());
        unmap_l2_blocks(&mut l2_l3, &VIRTUAL_L2);
        assert_eq!(translate(&l1, &l2_l3, VIRTUAL_TZRAM_PROGRAM.start()), None);
    }

    #[test]
    #[should_panic(expected = "page table entry is in use")]
    fn refuses_a_second_mapping() {
        let (_, mut l2_l3) = monitor_tables();
        let region = VIRTUAL_TZRAM_PROGRAM;
        map_pages(
            &mut l2_l3,
            region.start(),
            &region,
            Attributes::SECURE_RW_DATA,
        );
    }
}
