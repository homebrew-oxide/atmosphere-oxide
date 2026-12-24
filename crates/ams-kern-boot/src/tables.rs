// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The first page tables.
//!
//! The lower half of the addresses first maps the loader and the kernel where they
//! are. The upper half is what the kernel keeps. The entries here do not have the
//! marks of the kernel's own page tables, which add them when they take over.

use ams_kern_core::address::{PAGE_SIZE, PhysicalAddress, VirtualAddress};
use ams_kern_core::page_table::{
    Attributes, BLOCKS_PER_CONTIGUOUS_BLOCK, BLOCKS_PER_TABLE, DisableMerge, Entry, Level,
    MemoryType,
};

use crate::machine::{Machine, WORD_SIZE, random_between};
use crate::pages::Pages;

/// A size that a mapping can have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Kind {
    level: Level,
    is_contiguous: bool,
}

/// All sizes from the largest. The entries of 1 GiB are never contiguous.
const KINDS: [Kind; 5] = [
    Kind::new(Level::L1, false),
    Kind::new(Level::L2, true),
    Kind::new(Level::L2, false),
    Kind::new(Level::L3, true),
    Kind::new(Level::L3, false),
];

impl Kind {
    const fn new(level: Level, is_contiguous: bool) -> Self {
        Self {
            level,
            is_contiguous,
        }
    }

    const fn num_entries(self) -> usize {
        if self.is_contiguous {
            BLOCKS_PER_CONTIGUOUS_BLOCK
        } else {
            1
        }
    }

    const fn size(self) -> usize {
        self.level.block_size() * self.num_entries()
    }
}

/// An entry of a table and where it is.
#[derive(Clone, Copy, Debug)]
struct Slot {
    address: PhysicalAddress,
    level: Level,
    entry: Entry,
}

impl Slot {
    fn load(machine: &impl Machine, table: PhysicalAddress, level: Level, address: u64) -> Self {
        let address = table + level.index_of(address) * WORD_SIZE;
        Self {
            address,
            level,
            entry: Entry::from_raw(machine.read(address)),
        }
    }

    fn kind(&self) -> Kind {
        Kind::new(self.level, self.entry.is_contiguous())
    }

    /// Changes all entries of a block that starts here.
    fn store(
        &self,
        machine: &mut impl Machine,
        kind: Kind,
        block: Option<(PhysicalAddress, Attributes)>,
    ) {
        for index in 0..kind.num_entries() {
            let entry = block.map_or(Entry::EMPTY, |(address, attributes)| {
                let address = address + index * kind.level.block_size();
                block_entry(address, kind, attributes)
            });
            machine.write(self.address + index * WORD_SIZE, entry.to_raw());
        }
    }
}

/// Creates the entry of a block without the mark of the kernel.
fn block_entry(address: PhysicalAddress, kind: Kind, attributes: Attributes) -> Entry {
    let marked = Entry::block(
        address,
        kind.level,
        attributes,
        DisableMerge::empty(),
        kind.is_contiguous,
    );
    let mark = 1 << 58;
    Entry::from_raw(marked.to_raw() & !mark)
}

/// A block that is mapped.
#[derive(Clone, Copy, Debug)]
struct Block {
    slot: Slot,
    kind: Kind,
    physical: PhysicalAddress,
}

/// The page tables of both halves of the address space.
#[doc(alias = "KInitialPageTable")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tables {
    roots: [PhysicalAddress; 2],
}

impl Tables {
    /// Creates tables that map nothing.
    pub fn new(machine: &mut impl Machine, pages: &mut impl Pages) -> Self {
        Self {
            roots: core::array::from_fn(|_| pages.allocate_page(machine)),
        }
    }

    /// Takes the tables that a core uses from its registers for them.
    pub const fn from_registers(ttbr0: u64, ttbr1: u64) -> Self {
        const fn table(register: u64) -> PhysicalAddress {
            // An address space ID and other bits are around the address.
            PhysicalAddress::new(register & 0xFFFF_FFFF_F000)
        }
        Self {
            roots: [table(ttbr0), table(ttbr1)],
        }
    }

    /// Returns the tables for the lower and the upper half.
    #[doc(alias = "GetTtbr0L1TableAddress")]
    #[doc(alias = "GetTtbr1L1TableAddress")]
    pub const fn roots(&self) -> [PhysicalAddress; 2] {
        self.roots
    }

    const fn root_of(&self, address: VirtualAddress) -> PhysicalAddress {
        self.roots[(address.get() >> 63) as usize]
    }

    /// Finds the entry that decides about an address.
    fn slot(&self, machine: &impl Machine, address: VirtualAddress) -> Slot {
        let address_bits = address.get();
        let mut slot = Slot::load(machine, self.root_of(address), Level::L1, address_bits);
        while let Some(child) = slot.level.child()
            && slot.entry.is_mapped_table()
        {
            slot = Slot::load(machine, slot.entry.table_address(), child, address_bits);
        }
        slot
    }

    /// Finds the entry of a level for an address, and creates the tables above it.
    fn create_slot(
        &self,
        machine: &mut impl Machine,
        pages: &mut impl Pages,
        address: VirtualAddress,
        level: Level,
        attributes: Attributes,
    ) -> Slot {
        loop {
            let slot = self.slot(machine, address);
            assert!(!slot.entry.is_mapped(), "something else is mapped there");
            if slot.level <= level {
                return slot;
            }
            let table = pages.allocate_page(machine);
            // The table has to be empty before the MMU can find it.
            machine.synchronize();
            let never_execute = attributes.is_privileged_execute_never();
            let entry = Entry::table(table, true, never_execute, 0);
            machine.write(slot.address, entry.to_raw());
        }
    }

    /// Maps a range with blocks as large as possible.
    ///
    /// # Panics
    ///
    /// Panics if something is mapped there, or if a page is mapped in part.
    #[doc(alias = "Map")]
    pub fn map(
        &mut self,
        machine: &mut impl Machine,
        pages: &mut impl Pages,
        address: VirtualAddress,
        physical: PhysicalAddress,
        size: usize,
        attributes: Attributes,
    ) {
        assert!(
            address.is_aligned(PAGE_SIZE)
                && physical.is_aligned(PAGE_SIZE)
                && size.is_multiple_of(PAGE_SIZE)
        );
        let mut offset = 0;
        while offset < size {
            let (address, physical) = (address + offset, physical + offset);
            let kind = KINDS
                .into_iter()
                .find(|kind| {
                    address.is_aligned(kind.size())
                        && physical.is_aligned(kind.size())
                        && size - offset >= kind.size()
                })
                .expect("a page always fits");
            let slot = self.create_slot(machine, pages, address, kind.level, attributes);
            slot.store(machine, kind, Some((physical, attributes)));
            offset += kind.size();
        }
        machine.synchronize();
    }

    /// Returns whether nothing is mapped in a range.
    #[doc(alias = "IsFree")]
    pub fn is_free(&self, machine: &impl Machine, address: VirtualAddress, size: usize) -> bool {
        let mut offset = 0;
        while offset < size {
            let slot = self.slot(machine, address + offset);
            if slot.entry.is_mapped() {
                return false;
            }
            let block_size = slot.level.block_size();
            offset += block_size - (address + offset).offset_in(block_size);
        }
        true
    }

    /// Returns the blocks of a range that is mapped completely.
    ///
    /// # Panics
    ///
    /// Panics if a part is not mapped, or if a block is not in the range completely.
    fn blocks<'a, M: Machine>(
        &'a self,
        machine: &'a M,
        address: VirtualAddress,
        size: usize,
    ) -> impl Iterator<Item = Block> + use<'a, M> {
        let mut offset = 0;
        core::iter::from_fn(move || {
            if offset == size {
                return None;
            }
            let block = self.whole_block(machine, address + offset, size - offset);
            offset += block.kind.size();
            Some(block)
        })
    }

    fn block(&self, machine: &impl Machine, address: VirtualAddress) -> Block {
        let slot = self.slot(machine, address);
        assert!(slot.entry.is_mapped(), "the address is not mapped");
        Block {
            slot,
            kind: slot.kind(),
            physical: slot.entry.block_address(slot.level),
        }
    }

    /// Returns the block at the start of a range with this size.
    fn whole_block(&self, machine: &impl Machine, address: VirtualAddress, size: usize) -> Block {
        let block = self.block(machine, address);
        let block_size = block.kind.size();
        assert!(
            address.is_aligned(block_size) && size >= block_size,
            "only a part of the block is in the range"
        );
        block
    }

    /// Changes the attributes of a range.
    ///
    /// # Panics
    ///
    /// Panics if a part of it does not have the attributes `before`.
    #[doc(alias = "Reprotect")]
    pub fn reprotect(
        &mut self,
        machine: &mut impl Machine,
        address: VirtualAddress,
        size: usize,
        before: Attributes,
        after: Attributes,
    ) {
        let mut offset = 0;
        while offset < size {
            let block = self.whole_block(machine, address + offset, size - offset);
            assert_eq!(block.slot.entry.attributes(), before);
            // The TLB must not see both versions at the same time.
            block.slot.store(machine, block.kind, None);
            machine.invalidate_tlb();
            let mapping = Some((block.physical, after));
            block.slot.store(machine, block.kind, mapping);
            offset += block.kind.size();
        }
        machine.synchronize();
    }

    /// Returns where an address is in memory.
    #[doc(alias = "GetPhysicalAddress")]
    pub fn physical_address(
        &self,
        machine: &impl Machine,
        address: VirtualAddress,
    ) -> PhysicalAddress {
        let block = self.block(machine, address);
        block.physical + address.offset_in(block.kind.level.block_size())
    }

    /// Returns where a range starts in memory, whose blocks can be in another order.
    ///
    /// # Panics
    ///
    /// Panics if there is something else between its blocks.
    #[doc(alias = "GetPhysicalAddressOfRandomizedRange")]
    pub fn physical_start(
        &self,
        machine: &impl Machine,
        address: VirtualAddress,
        size: usize,
    ) -> PhysicalAddress {
        let (start, end) = self.blocks(machine, address, size).fold(
            (PhysicalAddress::new(u64::MAX), PhysicalAddress::NULL),
            |(start, end), block| {
                let block_end = block.physical + block.kind.size();
                (start.min(block.physical), end.max(block_end))
            },
        );
        assert_eq!(end - start, size, "the range is not in one piece");
        start
    }

    /// Swaps blocks of the same size at random, with their content.
    ///
    /// All of the memory must also be mapped where it is.
    #[doc(alias = "PhysicallyRandomize")]
    pub fn shuffle(&mut self, machine: &mut impl Machine, address: VirtualAddress, size: usize) {
        self.swap_blocks(machine, address, size, true);
        let start = self.physical_start(machine, address, size);
        machine.store_instructions(start, size);
    }

    /// Swaps blocks of the same size at random in memory that nothing uses yet.
    pub fn shuffle_unused(
        &mut self,
        machine: &mut impl Machine,
        address: VirtualAddress,
        size: usize,
    ) {
        self.swap_blocks(machine, address, size, false);
    }

    fn swap_blocks(
        &mut self,
        machine: &mut impl Machine,
        address: VirtualAddress,
        size: usize,
        with_content: bool,
    ) {
        for kind in KINDS {
            let nth = |machine: &_, index| {
                self.blocks(machine, address, size)
                    .filter(|block| block.kind == kind)
                    .nth(index)
                    .expect("the number of blocks stays the same")
            };
            let count = self
                .blocks(machine, address, size)
                .filter(|block| block.kind == kind)
                .count();
            for index in 0..count {
                let other = random_between(machine, index as u64, count as u64 - 1) as usize;
                if index != other {
                    let blocks = [nth(machine, index), nth(machine, other)];
                    swap(machine, blocks, with_content);
                }
            }
        }
    }

    /// Removes everything from the lower half except device memory.
    #[doc(alias = "UnmapTtbr0Entries")]
    pub fn unmap_identity(&mut self, machine: &mut impl Machine) {
        machine.synchronize();
        unmap_all(machine, self.roots[0], Level::L1);
        machine.invalidate_tlb();
    }
}

#[doc(alias = "SwapBlocks")]
fn swap(machine: &mut impl Machine, [first, second]: [Block; 2], with_content: bool) {
    let kind = first.kind;
    first.slot.store(machine, kind, None);
    second.slot.store(machine, kind, None);
    machine.invalidate_tlb();
    let content_size = if with_content { kind.size() } else { 0 };
    for offset in (0..content_size).step_by(WORD_SIZE) {
        let (one, other) = (first.physical + offset, second.physical + offset);
        let word = machine.read(one);
        let other_word = machine.read(other);
        machine.write(one, other_word);
        machine.write(other, word);
    }
    // The content has to be there before it can be reached.
    machine.synchronize();
    let of = |block: &Block| block.slot.entry.attributes();
    let mapping = (second.physical, of(&first));
    first.slot.store(machine, kind, Some(mapping));
    let mapping = (first.physical, of(&second));
    second.slot.store(machine, kind, Some(mapping));
    machine.synchronize();
}

/// Removes everything from a table that is not device memory, and returns whether
/// it is empty then.
fn unmap_all(machine: &mut impl Machine, table: PhysicalAddress, level: Level) -> bool {
    let mut is_empty = true;
    for index in 0..BLOCKS_PER_TABLE {
        let slot = table + index * WORD_SIZE;
        let entry = Entry::from_raw(machine.read(slot));
        if !entry.is_mapped() {
            continue;
        }
        let can_be_removed = match level.child() {
            Some(child) if entry.is_mapped_table() => {
                unmap_all(machine, entry.table_address(), child)
            }
            _ => {
                let attributes = entry.attributes();
                attributes.with_memory_type(MemoryType::Device) != attributes
            }
        };
        if can_be_removed {
            machine.write(slot, Entry::EMPTY.to_raw());
        } else {
            is_empty = false;
        }
    }
    is_empty
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use ams_kern_core::page_table::{Access, Shareability};

    use super::*;
    use crate::pages::PageAllocator;
    use crate::testing::{START, Simulated};

    const MIB: usize = 1 << 20;
    const GIB: usize = 1 << 30;
    const SIZE: usize = 4 * GIB;
    const PAGES: PhysicalAddress = PhysicalAddress::new(START.get() + 3 * GIB as u64);

    const DATA: Attributes = attributes(Access::KernelReadWrite, MemoryType::Normal);
    const CODE: Attributes = attributes(Access::KernelReadExecute, MemoryType::Normal);
    const DEVICE: Attributes = attributes(Access::KernelReadWrite, MemoryType::Device);

    const fn attributes(access: Access, memory_type: MemoryType) -> Attributes {
        Attributes::new(access, memory_type, Shareability::Inner, true)
    }

    struct Fixture {
        machine: Simulated,
        pages: PageAllocator,
        tables: Tables,
    }

    impl Fixture {
        fn new() -> Self {
            Self::with_seed(1)
        }

        fn with_seed(seed: u64) -> Self {
            let mut machine = Simulated::with_seed(START, SIZE, seed);
            let mut pages = PageAllocator::new(PAGES);
            let tables = Tables::new(&mut machine, &mut pages);
            Self {
                machine,
                pages,
                tables,
            }
        }

        fn map(&mut self, address: u64, physical: PhysicalAddress, size: usize, a: Attributes) {
            let address = VirtualAddress::new(address);
            self.tables.map(
                &mut self.machine,
                &mut self.pages,
                address,
                physical,
                size,
                a,
            );
        }

        fn kinds(&self, address: u64, size: usize) -> Vec<(Level, bool)> {
            self.tables
                .blocks(&self.machine, VirtualAddress::new(address), size)
                .map(|block| (block.kind.level, block.kind.is_contiguous))
                .collect()
        }

        fn physical(&self, address: u64) -> PhysicalAddress {
            self.tables
                .physical_address(&self.machine, VirtualAddress::new(address))
        }
    }

    const BASE: u64 = 0xFFFF_FFC0_0000_0000;

    #[test]
    fn blocks_are_as_large_as_possible() {
        let mut fixture = Fixture::new();
        // From one page before a contiguous block to one page after 1 GiB.
        let offset = (2 * MIB) - 0x1_1000;
        let size = 0x1_1000 + (GIB - 2 * MIB) + GIB + 0x1000;
        fixture.map(BASE + offset as u64, START + offset, size, DATA);
        let kinds = fixture.kinds(BASE + offset as u64, size);
        let mut expected = std::vec![(Level::L3, false), (Level::L3, true)];
        expected.extend([(Level::L2, false); 15]);
        expected.extend([(Level::L2, true); 31]);
        expected.extend([(Level::L1, false), (Level::L3, false)]);
        assert_eq!(kinds, expected);
        for address in [
            offset,
            offset + 0x1234,
            77 * MIB + 5,
            GIB + 9,
            2 * GIB + 0xFFF,
        ] {
            assert_eq!(fixture.physical(BASE + address as u64), START + address);
        }
    }

    #[test]
    fn entries_have_no_marks_of_the_kernel() {
        let mut fixture = Fixture::new();
        fixture.map(BASE, START, 0x1000, CODE);
        let slot = fixture
            .tables
            .slot(&fixture.machine, VirtualAddress::new(BASE));
        // This is inner shareable normal memory that the kernel can execute.
        assert_eq!(slot.entry.to_raw(), 0x0040_0000_8000_0783 | 8);
        let [_, high] = fixture.tables.roots();
        let table = fixture.machine.read(high + 256 * WORD_SIZE);
        assert_eq!(table >> 48, 0x3000);
        assert_eq!(table & 0xFFF, 3);
        // Memory that is not executable has tables that say so too.
        fixture.map(BASE + GIB as u64, START, 0x1000, DATA);
        let table = fixture.machine.read(high + 257 * WORD_SIZE);
        assert_eq!(table >> 48, 0x3800);
    }

    #[test]
    fn free_ranges_are_found_on_all_levels() {
        let mut fixture = Fixture::new();
        let is_free = |fixture: &Fixture, address: usize, size| {
            let address = VirtualAddress::new(BASE + address as u64);
            fixture.tables.is_free(&fixture.machine, address, size)
        };
        assert!(is_free(&fixture, 0, 4 * GIB));
        fixture.map(
            BASE + (2 * GIB + 4 * MIB + 0x5000) as u64,
            START,
            0x1000,
            DATA,
        );
        assert!(!is_free(&fixture, 0, 4 * GIB));
        assert!(is_free(&fixture, 0, 2 * GIB + 4 * MIB + 0x5000));
        assert!(!is_free(&fixture, 0x1000, 2 * GIB + 4 * MIB + 0x5000));
        assert!(is_free(&fixture, 2 * GIB + 4 * MIB + 0x6000, 2 * GIB));
        fixture.map(BASE + 3 * GIB as u64, START, GIB, DATA);
        assert!(!is_free(&fixture, 3 * GIB + 0x5000, 0x1000));
    }

    #[test]
    #[should_panic(expected = "something else is mapped")]
    fn mappings_do_not_replace_others() {
        let mut fixture = Fixture::new();
        fixture.map(BASE, START, 2 * MIB, DATA);
        fixture.map(BASE + 0x3000, START, 0x1000, DATA);
    }

    #[test]
    fn attributes_change_in_place() {
        let mut fixture = Fixture::new();
        let size = 2 * MIB + 0x1_1000;
        fixture.map(BASE, START, size, DATA);
        let before = fixture.kinds(BASE, size);
        let address = VirtualAddress::new(BASE);
        fixture
            .tables
            .reprotect(&mut fixture.machine, address, size, DATA, CODE);
        assert_eq!(fixture.kinds(BASE, size), before);
        let blocks = fixture.tables.blocks(&fixture.machine, address, size);
        assert!(
            blocks
                .into_iter()
                .all(|block| block.slot.entry.attributes() == CODE)
        );
        assert_eq!(fixture.physical(BASE + 0x1_0FFF), START + 0x1_0FFF);
    }

    #[test]
    #[should_panic(expected = "only a part")]
    fn attributes_change_for_whole_blocks() {
        let mut fixture = Fixture::new();
        fixture.map(BASE, START, 0x1_0000, DATA);
        let address = VirtualAddress::new(BASE);
        fixture
            .tables
            .reprotect(&mut fixture.machine, address, 0x8000, DATA, CODE);
    }

    #[test]
    fn shuffled_blocks_keep_their_content_and_attributes() {
        let mut orders = Vec::new();
        for seed in 1..5 {
            let mut fixture = Fixture::with_seed(seed);
            // Eight pages, three contiguous blocks and four pages.
            let start = START + 0x8000;
            let size = 0x3_C000;
            fixture.map(BASE + 0x8000, start, 0xC000, CODE);
            fixture.map(BASE + 0x1_4000, start + 0xC000, size - 0xC000, DATA);
            for offset in (0..size).step_by(WORD_SIZE) {
                fixture.machine.write(start + offset, offset as u64);
            }
            let kinds = fixture.kinds(BASE + 0x8000, size);
            let address = VirtualAddress::new(BASE + 0x8000);
            fixture.tables.shuffle(&mut fixture.machine, address, size);
            assert_eq!(fixture.kinds(BASE + 0x8000, size), kinds);
            for offset in (0..size).step_by(WORD_SIZE) {
                let physical = fixture.physical(address.get() + offset as u64);
                assert_eq!(fixture.machine.read(physical), offset as u64);
            }
            for (offset, attributes) in [(0, CODE), (0xB000, CODE), (0xC000, DATA)] {
                let slot = fixture.tables.slot(&fixture.machine, address + offset);
                assert_eq!(slot.entry.attributes(), attributes);
            }
            assert_eq!(
                fixture
                    .tables
                    .physical_start(&fixture.machine, address, size),
                start
            );
            assert_eq!(fixture.machine.instructions, [(start, size)]);
            orders.push(fixture.physical(address.get()));
        }
        orders.dedup();
        assert!(orders.len() > 1);
    }

    #[test]
    fn unused_memory_is_shuffled_without_its_content() {
        let mut fixture = Fixture::new();
        let size = 0x2_0000;
        fixture.map(BASE + 0x1000, START + 0x3000, size, DATA);
        fixture.machine.write(START + 0x5008, 7);
        let address = VirtualAddress::new(BASE + 0x1000);
        let tables = &mut fixture.tables;
        tables.shuffle_unused(&mut fixture.machine, address, size);
        let start = tables.physical_start(&fixture.machine, address, size);
        assert_eq!(start, START + 0x3000);
        assert_eq!(fixture.machine.read(START + 0x5008), 7);
        assert_ne!(fixture.physical(address.get()), start);
        assert!(fixture.machine.instructions.is_empty());
    }

    #[test]
    #[should_panic(expected = "not in one piece")]
    fn a_range_with_a_gap_has_no_start() {
        let mut fixture = Fixture::new();
        fixture.map(BASE, START, 0x1000, DATA);
        fixture.map(BASE + 0x1000, START + 0x2000, 0x1000, DATA);
        let address = VirtualAddress::new(BASE);
        fixture
            .tables
            .physical_start(&fixture.machine, address, 0x2000);
    }

    #[test]
    fn devices_stay_in_the_lower_half() {
        let mut fixture = Fixture::new();
        fixture.map(START.get(), START, GIB + 2 * MIB + 0x1000, DATA);
        fixture.map(
            0x5004_1000,
            PhysicalAddress::new(0x5004_1000),
            0x1000,
            DEVICE,
        );
        fixture.map(0x5005_0000, PhysicalAddress::new(0x5005_0000), 0x1000, DATA);
        fixture.map(BASE, START, 0x1000, DATA);
        let tables = &mut fixture.tables;
        tables.unmap_identity(&mut fixture.machine);
        let is_free = |address, size| {
            let address = VirtualAddress::new(address);
            fixture.tables.is_free(&fixture.machine, address, size)
        };
        assert!(is_free(START.get(), 4 * GIB));
        assert!(is_free(0x5005_0000, 0x1000));
        assert!(!is_free(0x5004_1000, 0x1000));
        assert!(!is_free(BASE, 0x1000));
        let [low, _] = fixture.tables.roots();
        // Only the table that is still needed is left.
        let entries = (0..512).filter(|index| fixture.machine.read(low + index * 8) != 0);
        assert_eq!(entries.count(), 1);
    }

    #[test]
    fn registers_contain_more_than_the_tables() {
        let tables = Tables::from_registers(0x8123_4000 | 5 << 48 | 1, 0x8123_5000);
        assert_eq!(
            tables.roots(),
            [0x8123_4000, 0x8123_5000].map(PhysicalAddress::new)
        );
    }
}
