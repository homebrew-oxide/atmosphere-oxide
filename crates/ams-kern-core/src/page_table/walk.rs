// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use super::entry::{BLOCKS_PER_CONTIGUOUS_BLOCK, BLOCKS_PER_TABLE, DisableMerge, Entry, Level};
use crate::address::{PAGE_SIZE, PhysicalAddress, ProcessAddress};

/// The memory that contains page tables, by physical address.
///
/// Every table fills one page. Entries are only accessed as a whole, since the
/// MMU can read them at any time.
pub trait TableMemory {
    fn read(&self, entry: PhysicalAddress) -> Entry;

    fn write(&mut self, entry: PhysicalAddress, value: Entry);

    /// Reads entries of one table that are next to each other.
    fn read_all(&self, first: PhysicalAddress, count: usize) -> impl Iterator<Item = Entry> {
        (0..count).map(move |index| self.read(entry_at(first, index)))
    }

    /// Writes entries of one table that are next to each other.
    fn write_all(&mut self, first: PhysicalAddress, entries: impl ExactSizeIterator<Item = Entry>) {
        for (index, entry) in entries.enumerate() {
            self.write(entry_at(first, index), entry);
        }
    }

    /// Makes earlier writes visible to the MMUs of all cores before later ones.
    /// This is needed before a new table is linked.
    fn order_writes(&mut self);

    /// Tells that entries which the MMU can know have changed.
    #[doc(alias = "EntryUpdatedCallback")]
    fn note_updated(&mut self);
}

/// What the page table has at an address.
#[doc(alias = "TraversalEntry")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Block {
    /// The physical address, or `None` if nothing is there. An entry can also have
    /// an address if it is not mapped.
    pub address: Option<PhysicalAddress>,
    /// The size of the whole block, even if the address is inside of it.
    pub size: usize,
    pub disable_merge: DisableMerge,
}

/// A place in a page table.
#[doc(alias = "TraversalContext")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    /// The addresses of the entries on the way, by level. Only `level` and those
    /// above it are used.
    pub entries: [PhysicalAddress; Level::COUNT],
    /// The level of the block.
    pub level: Level,
    pub is_contiguous: bool,
}

impl Cursor {
    /// Returns the address of the entry of the block.
    pub fn entry(&self) -> PhysicalAddress {
        self.entries[self.level as usize]
    }

    /// Returns the address of the entry of the table that contains the block.
    pub fn parent(&self) -> Option<PhysicalAddress> {
        Some(self.entries[self.level.parent()? as usize])
    }

    /// Returns the address of the first entry of a contiguous block.
    pub fn first_contiguous(&self) -> PhysicalAddress {
        self.entry()
            .align_down(BLOCKS_PER_CONTIGUOUS_BLOCK * size_of::<Entry>())
    }

    /// Returns the size of the block.
    pub fn block_size(&self) -> usize {
        if self.is_contiguous {
            self.level.contiguous_block_size()
        } else {
            self.level.block_size()
        }
    }

    /// Returns what the entry at this place describes, `offset` bytes after its
    /// start.
    fn load(&mut self, memory: &impl TableMemory, offset: usize) -> Block {
        let entry = memory.read(self.entry());
        self.is_contiguous = entry.is_contiguous();
        Block {
            address: entry
                .is_block(self.level)
                .then(|| entry.block_address(self.level) + offset),
            size: self.block_size(),
            disable_merge: entry.disable_merge(),
        }
    }
}

/// A page table with three levels.
///
/// The table of the kernel covers the end of the address space, and the one of
/// a process covers the start.
#[doc(alias = "KPageTableImpl")]
#[derive(Debug)]
pub struct PageTable {
    root: PhysicalAddress,
    is_kernel: bool,
    num_l1_entries: usize,
}

const fn entry_at(table: PhysicalAddress, index: usize) -> PhysicalAddress {
    PhysicalAddress::new(table.get() + (index * size_of::<Entry>()) as u64)
}

impl PageTable {
    #[doc(alias = "InitializeForProcess")]
    pub const fn for_process(root: PhysicalAddress, address_space_size: usize) -> Self {
        Self {
            root,
            is_kernel: false,
            num_l1_entries: address_space_size.div_ceil(Level::L1.block_size()),
        }
    }

    /// Takes over the table that the kernel was started with. This adds what the
    /// other operations expect in the entries.
    #[doc(alias = "InitializeForKernel")]
    pub fn for_kernel(
        memory: &mut impl TableMemory,
        root: PhysicalAddress,
        address_space_size: usize,
    ) -> Self {
        let table = Self {
            root,
            is_kernel: true,
            num_l1_entries: address_space_size.div_ceil(Level::L1.block_size()),
        };
        for index in 0..table.num_l1_entries {
            let l1 = entry_at(root, index);
            Self::adopt(memory, l1, |memory, table| {
                for l2 in (0..BLOCKS_PER_TABLE).map(|index| entry_at(table, index)) {
                    Self::adopt(memory, l2, |memory, table| {
                        for l3 in (0..BLOCKS_PER_TABLE).map(|index| entry_at(table, index)) {
                            let page = memory.read(l3);
                            if page.is_mapped() {
                                memory.write(l3, page.with_block_mark());
                            }
                        }
                    });
                }
            });
        }
        table
    }

    fn adopt<M: TableMemory>(
        memory: &mut M,
        at: PhysicalAddress,
        adopt_table: impl FnOnce(&mut M, PhysicalAddress),
    ) {
        let entry = memory.read(at);
        if entry.is_mapped_table() {
            let table = entry.table_address();
            let used = (0..BLOCKS_PER_TABLE)
                .filter(|&index| memory.read(entry_at(table, index)).is_mapped())
                .count();
            // The extra reference keeps every table of the kernel forever.
            let entry = entry.with_table_references(used + 1);
            memory.write(at, entry.with_block_mark());
            adopt_table(memory, table);
        } else if entry.is_mapped() {
            memory.write(at, entry.with_block_mark());
        }
    }

    pub const fn root(&self) -> PhysicalAddress {
        self.root
    }

    pub const fn is_kernel(&self) -> bool {
        self.is_kernel
    }

    #[doc(alias = "GetNumL1Entries")]
    pub const fn num_l1_entries(&self) -> usize {
        self.num_l1_entries
    }

    /// Returns the entry of the first level for an address in this table.
    fn l1_entry(&self, address: ProcessAddress) -> Option<PhysicalAddress> {
        const L1_SIZE_BITS: u32 = 39;
        let address = address.get();
        let above = address >> L1_SIZE_BITS & (BLOCKS_PER_TABLE as u64 - 1);
        let index = Level::L1.index_of(address);
        let index = if self.is_kernel {
            let first = BLOCKS_PER_TABLE - self.num_l1_entries;
            if above != BLOCKS_PER_TABLE as u64 - 1 {
                return None;
            }
            index.checked_sub(first)?
        } else {
            if above != 0 || index >= self.num_l1_entries {
                return None;
            }
            index
        };
        Some(entry_at(self.root, index))
    }

    /// Finds the block at an address. Returns `None` if the address is outside of
    /// the table.
    #[doc(alias = "BeginTraversal")]
    pub fn find(
        &self,
        memory: &impl TableMemory,
        address: ProcessAddress,
    ) -> Option<(Cursor, Block)> {
        let mut cursor = Cursor {
            entries: [PhysicalAddress::NULL; Level::COUNT],
            level: Level::L1,
            is_contiguous: false,
        };
        cursor.entries[Level::L1 as usize] = self.l1_entry(address)?;
        while let Some(child) = cursor.level.child()
            && let entry = memory.read(cursor.entry())
            && entry.is_mapped_table()
        {
            let index = child.index_of(address.get());
            cursor.entries[child as usize] = entry_at(entry.table_address(), index);
            cursor.level = child;
        }
        let offset = address.offset_in(cursor.level.block_size());
        let block = cursor.load(memory, offset);
        Some((cursor, block))
    }

    /// Moves to the start of the next block. Returns `None` at the end of the
    /// table. Then the cursor cannot be used anymore.
    #[doc(alias = "ContinueTraversal")]
    pub fn advance(&self, memory: &impl TableMemory, cursor: &mut Cursor) -> Option<Block> {
        cursor.entries[cursor.level as usize] = if cursor.is_contiguous {
            cursor.first_contiguous() + BLOCKS_PER_CONTIGUOUS_BLOCK * size_of::<Entry>()
        } else {
            cursor.entry() + size_of::<Entry>()
        };
        while cursor.entry().is_aligned(PAGE_SIZE)
            && let Some(parent) = cursor.level.parent()
        {
            cursor.entries[parent as usize] += size_of::<Entry>();
            cursor.level = parent;
        }
        if cursor.level == Level::L1 && cursor.entry() >= entry_at(self.root, self.num_l1_entries) {
            return None;
        }
        while let Some(child) = cursor.level.child()
            && let entry = memory.read(cursor.entry())
            && entry.is_mapped_table()
        {
            cursor.entries[child as usize] = entry.table_address();
            cursor.level = child;
        }
        Some(cursor.load(memory, 0))
    }

    #[doc(alias = "GetPhysicalAddress")]
    pub fn physical_address(
        &self,
        memory: &impl TableMemory,
        address: ProcessAddress,
    ) -> Option<PhysicalAddress> {
        self.find(memory, address)?.1.address
    }

    /// Returns the address that the entry of a cursor translates.
    #[doc(alias = "GetAddressForContext")]
    pub fn address_of(&self, cursor: &Cursor) -> ProcessAddress {
        let mut address = ProcessAddress::NULL;
        if self.is_kernel {
            address -= self.num_l1_entries * Level::L1.block_size();
        }
        let mut level = cursor.level;
        loop {
            let index = cursor.entries[level as usize].offset_in(PAGE_SIZE) / size_of::<Entry>();
            address += index * level.block_size();
            match level.parent() {
                Some(parent) => level = parent,
                None => return address,
            }
        }
    }

    /// Merges the neighbors of the block at a cursor by one step: 16 blocks into a
    /// contiguous one, or a whole table into a block of the next level. Then the
    /// cursor is at the new block.
    ///
    /// Returns `None` if they do not fit together. If a table is not needed
    /// anymore, the result contains its address. It can be used for something else
    /// after the TLB has forgotten it.
    #[doc(alias = "MergePages")]
    pub fn merge(
        memory: &mut impl TableMemory,
        cursor: &mut Cursor,
    ) -> Option<Option<PhysicalAddress>> {
        let level = cursor.level;
        let (count, first, target) = if cursor.is_contiguous {
            let parent = level.parent()?;
            (
                BLOCKS_PER_TABLE,
                cursor.entry().align_down(PAGE_SIZE),
                parent,
            )
        } else {
            (
                BLOCKS_PER_CONTIGUOUS_BLOCK,
                cursor.first_contiguous(),
                level,
            )
        };
        let size = count * level.block_size();

        let head = memory.read(first);
        let block = head.block_address(level).align_down(size);
        let attributes = head.attributes();
        let first_entry = Entry::block(
            block,
            level,
            attributes,
            DisableMerge::empty(),
            cursor.is_contiguous,
        );
        let mut disable_merge = DisableMerge::empty();
        for (index, entry) in memory.read_all(first, count).enumerate() {
            let expected = first_entry.to_raw() + (index * level.block_size()) as u64;
            if entry.to_raw() == expected {
                continue;
            }
            let flags = entry.disable_merge();
            let heads = flags.difference(DisableMerge::TAIL);
            if entry.without_disable_merge().to_raw() != expected
                || (index > 0 && !heads.is_empty())
                || (index < count - 1 && flags.contains(DisableMerge::TAIL))
            {
                return None;
            }
            disable_merge |= flags;
        }

        if target == level {
            let parts = (0..count).map(|index| {
                let address = block + index * level.block_size();
                Entry::block(address, level, attributes, disable_merge, true)
            });
            memory.write_all(first, parts);
            memory.note_updated();
            cursor.entries[level as usize] = first;
            cursor.is_contiguous = true;
            Some(None)
        } else {
            let entry = Entry::block(block, target, attributes, disable_merge, false);
            memory.write(cursor.entries[target as usize], entry);
            memory.note_updated();
            cursor.level = target;
            cursor.is_contiguous = false;
            Some(Some(first))
        }
    }

    /// Splits the block at a cursor by one step: a contiguous one into its 16
    /// blocks, or a block into a table with contiguous blocks. Then the cursor is
    /// at the part that contains `address`.
    ///
    /// The second case needs a page for the table.
    ///
    /// # Panics
    ///
    /// Panics if the block is a page, or if `new_table` is missing.
    #[doc(alias = "SeparatePages")]
    pub fn separate(
        &self,
        memory: &mut impl TableMemory,
        cursor: &mut Cursor,
        address: ProcessAddress,
        new_table: Option<PhysicalAddress>,
    ) -> Block {
        if cursor.is_contiguous {
            let level = cursor.level;
            let first = cursor.first_contiguous();
            let head = memory.read(first);
            let parts = 0..BLOCKS_PER_CONTIGUOUS_BLOCK;
            memory.write_all(
                first,
                parts.map(|index| head.separate_contiguous(index, level)),
            );
            memory.note_updated();
            let index = level.index_of(address.get()) % BLOCKS_PER_CONTIGUOUS_BLOCK;
            cursor.entries[level as usize] = entry_at(first, index);
        } else {
            let level = cursor.level.child().expect("a page has no parts");
            let table = new_table.expect("splitting a block needs a table");
            let block = memory.read(cursor.entry());
            // Only the first parts and the last one can have flags. Without a decision
            // for each of the others, this takes half as long.
            let plain = block.without_disable_merge();
            let parts = 0..BLOCKS_PER_TABLE;
            memory.write_all(table, parts.map(|index| plain.separate(index, level)));
            for index in (0..BLOCKS_PER_CONTIGUOUS_BLOCK).chain([BLOCKS_PER_TABLE - 1]) {
                memory.write(entry_at(table, index), block.separate(index, level));
            }
            memory.order_writes();
            let entry = Entry::table(table, self.is_kernel, true, BLOCKS_PER_TABLE);
            memory.write(cursor.entry(), entry);
            memory.note_updated();
            cursor.entries[level as usize] = entry_at(table, level.index_of(address.get()));
            cursor.level = level;
        }
        cursor.load(memory, address.offset_in(cursor.level.block_size()))
    }

    /// Returns the number of pages that the table itself uses.
    #[doc(alias = "CountPageTables")]
    pub fn count_tables(&self, memory: &impl TableMemory) -> usize {
        let tables = |table, count| {
            (0..count)
                .map(move |index| memory.read(entry_at(table, index)))
                .filter(|entry| entry.is_mapped_table())
        };
        let l2_tables = tables(self.root, self.num_l1_entries);
        1 + l2_tables
            .map(|entry| 1 + tables(entry.table_address(), BLOCKS_PER_TABLE).count())
            .sum::<usize>()
    }
}

#[cfg(test)]
mod tests;
