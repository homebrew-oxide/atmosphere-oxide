// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Changes of the entries of a page table.
//!
//! Nothing here looks at the memory blocks. The caller has checked with them that
//! a change is allowed.

use core::sync::atomic::Ordering::Relaxed;

use ams_kern_arch::cpu;
use ams_kern_arch::exception::ThreadFlags;
use ams_kern_base::thread::FlagGuard;
use ams_kern_base::{cache, sched};
use ams_kern_core::address::{PAGE_SIZE, PhysicalAddress, ProcessAddress};
use ams_kern_core::memory::Permission;
use ams_kern_core::page_table::{
    self, Access, Attributes, BLOCKS_PER_CONTIGUOUS_BLOCK, BLOCKS_PER_TABLE, Block, Cursor, Entry,
    Level, MemoryType, PageTable, Shareability, TableMemory,
};
use ams_results::{Error, svc};
use ams_util::{GIB, KIB, MIB};
use bitflags::bitflags;

use super::pieces::Pieces;
use crate::linear::LinearMap;
use crate::memory::KernelMemory;
use crate::pages::group::{OpenPages, PageGroup};
use crate::resource::SystemResource;

/// The sizes of blocks to map memory with.
///
/// Blocks of 4 MiB do not help the processor, but the memory controller.
#[doc(alias = "BlockSizes")]
pub(super) const BLOCK_SIZES: [usize; 6] = [
    Level::L3.block_size(),
    CONTIGUOUS_PAGE_SIZE,
    Level::L2.block_size(),
    4 * MIB,
    Level::L2.contiguous_block_size(),
    Level::L1.block_size(),
];

const CONTIGUOUS_PAGE_SIZE: usize = Level::L3.contiguous_block_size();

const _: () = assert!(CONTIGUOUS_PAGE_SIZE == 64 * KIB && BLOCK_SIZES[5] == GIB);

#[doc(alias = "GetSmallerAlignment")]
pub(super) fn smaller_block_size(size: usize) -> usize {
    let index = BLOCK_SIZES.iter().position(|other| *other == size);
    BLOCK_SIZES[index.expect("this is the size of a block") - 1]
}

#[doc(alias = "GetLargerAlignment")]
fn larger_block_size(size: usize) -> usize {
    let index = BLOCK_SIZES.iter().position(|other| *other == size);
    BLOCK_SIZES[index.expect("this is the size of a block") + 1]
}

bitflags! {
    /// How a change affects which neighbors the pages can be merged with.
    #[doc(alias = "DisableMergeAttribute")]
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(super) struct Merging: u8 {
        const DISABLE_HEAD = 1 << 0;
        const DISABLE_HEAD_AND_BODY = 1 << 1;
        const ENABLE_HEAD_AND_BODY = 1 << 2;
        const DISABLE_TAIL = 1 << 3;
        const ENABLE_TAIL = 1 << 4;
        const ENABLE_AND_MERGE_HEAD_BODY_TAIL = 1 << 5;

        const ENABLE_HEAD_BODY_TAIL = Self::ENABLE_HEAD_AND_BODY.bits() | Self::ENABLE_TAIL.bits();
        const DISABLE_HEAD_BODY_TAIL =
            Self::DISABLE_HEAD_AND_BODY.bits() | Self::DISABLE_TAIL.bits();
    }
}

/// What new entries look like.
#[doc(alias = "KPageProperties")]
#[derive(Clone, Copy, Debug)]
pub(super) struct Properties {
    pub permission: Permission,
    pub memory_type: MemoryType,
    pub merging: Merging,
}

impl Properties {
    /// Returns properties for normal memory.
    pub const fn new(permission: Permission, merging: Merging) -> Self {
        Self {
            permission,
            memory_type: MemoryType::Normal,
            merging,
        }
    }

    /// Makes the processor access the memory without its caches if `value` is set.
    pub const fn uncached(self, value: bool) -> Self {
        let memory_type = if value {
            MemoryType::NormalNotCacheable
        } else {
            self.memory_type
        };
        Self {
            memory_type,
            ..self
        }
    }

    /// # Panics
    ///
    /// Panics if the entry would be a danger to the kernel.
    #[doc(alias = "GetEntryTemplate")]
    pub fn attributes(&self, is_kernel: bool) -> Attributes {
        let permission = self.permission;
        assert!(!permission.contains(Permission::KERNEL_EXECUTE));
        let is_executable = permission.contains(Permission::USER_EXECUTE);
        if is_executable {
            assert_eq!(self.memory_type, MemoryType::Normal);
            // The bit that only processes have for reading makes no difference.
            let others = (permission | Permission::USER_READ).difference(Permission::USER_READ);
            assert_eq!(others, Permission::USER_EXECUTE);
            assert!(permission.contains(Permission::KERNEL_READ));
        }
        let access = [
            (Permission::USER_READ_WRITE, Access::UserReadWrite),
            (Permission::USER_READ, Access::UserRead),
            (Permission::KERNEL_READ_WRITE, Access::KernelReadWrite),
            (Permission::KERNEL_READ, Access::KernelRead),
        ]
        .into_iter()
        .find(|(other, _)| permission & Permission::USER_READ_WRITE == *other);
        let (_, access) = access.expect("the permission is possible");
        let is_mapped = !permission.contains(Permission::NOT_MAPPED);
        Attributes::new(access, self.memory_type, Shareability::Inner, is_mapped)
            .with_global(is_kernel)
            .with_user_execute_never(!is_executable)
    }
}

/// The entries of one address space in memory.
#[derive(Debug)]
pub(super) struct Entries {
    linear: &'static LinearMap,
    /// The number of the address space of a process.
    process_space: Option<u16>,
}

impl Entries {
    pub fn new(linear: &'static LinearMap, process_space: Option<u16>) -> Self {
        Self {
            linear,
            process_space,
        }
    }

    fn update_tlb(&self, invalidate: impl FnOnce()) {
        cpu::synchronize_writes_shareable();
        let _flag = FlagGuard::new(ThreadFlags::IN_TLB_MAINTENANCE);
        invalidate();
    }

    /// Tells that the entry of a page of the kernel has changed.
    #[doc(alias = "NoteSingleKernelPageUpdated")]
    fn note_kernel_page_updated(&self, page: ProcessAddress) {
        self.update_tlb(|| cpu::invalidate_tlb_of_page(page));
    }

    fn add_references(&mut self, table: PhysicalAddress, count: usize) {
        let entry = self.read(table);
        let references = entry.table_references() + count;
        self.write(table, entry.with_table_references(references));
    }

    /// Returns how many are left.
    fn remove_references(&mut self, table: PhysicalAddress, count: usize) -> usize {
        let entry = self.read(table);
        let references = entry.table_references().checked_sub(count);
        let references = references.expect("the table has references");
        self.write(table, entry.with_table_references(references));
        references
    }
}

// A build for the size would call these for each entry.
impl TableMemory for Entries {
    #[inline(always)]
    fn read(&self, entry: PhysicalAddress) -> Entry {
        Entry::from_raw(self.linear.word(entry).load(Relaxed))
    }

    #[inline(always)]
    fn write(&mut self, entry: PhysicalAddress, value: Entry) {
        self.linear.word(entry).store(value.to_raw(), Relaxed);
    }

    #[inline(always)]
    fn read_all(&self, first: PhysicalAddress, count: usize) -> impl Iterator<Item = Entry> {
        let words = self.linear.long_words(first, count);
        words.iter().map(|word| Entry::from_raw(word.load(Relaxed)))
    }

    #[inline(always)]
    fn write_all(&mut self, first: PhysicalAddress, entries: impl ExactSizeIterator<Item = Entry>) {
        let words = self.linear.long_words(first, entries.len());
        for (word, entry) in words.iter().zip(entries) {
            word.store(entry.to_raw(), Relaxed);
        }
    }

    fn order_writes(&mut self) {
        cpu::synchronize_writes_shareable();
    }

    #[doc(alias = "NoteUpdated")]
    fn note_updated(&mut self) {
        self.update_tlb(|| match self.process_space {
            Some(id) => cpu::invalidate_tlb_of_address_space(id),
            None => cpu::invalidate_tlb_for_data(),
        });
    }
}

/// Whether other cores may still use pages while their permissions change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Refresh {
    /// They can.
    No,
    /// Unmaps the pages for a moment, and makes all cores notice that.
    #[doc(alias = "OperationType_ChangePermissionsAndRefresh")]
    Yes,
    /// Also writes back what the caches have.
    #[doc(alias = "OperationType_ChangePermissionsAndRefreshAndFlush")]
    AndFlush,
}

/// How blocks are mapped.
#[derive(Clone, Copy, Debug)]
struct BlockOptions {
    attributes: Attributes,
    /// Whether the first block cannot be merged with what is before it.
    disable_head_merge: bool,
    can_reuse: bool,
}

/// Changes a page table, while the caller has its lock.
///
/// Tables that are not needed anymore stay with this until it is dropped. An
/// operation with `can_reuse` can use them again, so undoing something cannot fail.
#[doc(alias = "KScopedPageTableUpdater")]
#[derive(Debug)]
pub(super) struct Updater<'a> {
    table: &'a PageTable,
    resource: &'a SystemResource,
    memory: &'static KernelMemory,
    entries: Entries,
    /// The first of the unused tables. Each has the address of the next one in its
    /// first word.
    unused: PhysicalAddress,
}

impl<'a> Updater<'a> {
    /// `process_space` is the number of the address space, unless the table is the
    /// one of the kernel.
    pub fn new(
        table: &'a PageTable,
        resource: &'a SystemResource,
        process_space: Option<u16>,
    ) -> Self {
        let memory = resource.memory();
        Self {
            table,
            resource,
            memory,
            entries: Entries::new(memory.linear(), process_space),
            unused: PhysicalAddress::NULL,
        }
    }

    #[doc(alias = "AllocatePageTable")]
    fn allocate_table(&mut self, can_reuse: bool) -> Result<PhysicalAddress, Error> {
        if let Some(table) = self.resource.allocate_table() {
            return Ok(table);
        }
        if can_reuse && let Some(table) = self.take_unused_table() {
            return Ok(table);
        }
        Err(svc::OUT_OF_RESOURCE)
    }

    #[doc(alias = "FreePageTable")]
    fn free_table(&mut self, table: PhysicalAddress) {
        let next = self.unused.get();
        self.entries.linear.word(table).store(next, Relaxed);
        self.unused = table;
    }

    fn take_unused_table(&mut self) -> Option<PhysicalAddress> {
        let table = self.unused;
        if table.is_null() {
            return None;
        }
        let next = self.entries.linear.word(table).swap(0, Relaxed);
        self.unused = PhysicalAddress::new(next);
        Some(table)
    }

    fn find(&self, address: ProcessAddress) -> (Cursor, Block) {
        self.table
            .find(&self.entries, address)
            .expect("the address is in the table")
    }

    fn advance(&self, cursor: &mut Cursor) -> Block {
        self.table
            .advance(&self.entries, cursor)
            .expect("the address is in the table")
    }

    fn attributes(&self, properties: &Properties) -> Attributes {
        properties.attributes(self.table.is_kernel())
    }

    pub fn note_updated(&mut self) {
        self.entries.note_updated();
    }

    /// Removes the block at a cursor and then the tables that are empty because of
    /// that. After that, the cursor is at the last entry that was removed.
    ///
    /// Returns whether there were such tables.
    fn remove(
        &mut self,
        cursor: &mut Cursor,
        mut free_table: impl FnMut(&mut Self, PhysicalAddress),
    ) -> bool {
        let (first, count) = if cursor.is_contiguous {
            (cursor.first_contiguous(), BLOCKS_PER_CONTIGUOUS_BLOCK)
        } else {
            (cursor.entry(), 1)
        };
        let empty = (0..count).map(|_| Entry::EMPTY);
        self.entries.write_all(first, empty);
        cursor.is_contiguous = false;
        cursor.entries[cursor.level as usize] = first + (count - 1) * size_of::<Entry>();

        let mut has_removed_table = false;
        let mut num_removed = count;
        while let Some(parent) = cursor.level.parent() {
            let entry = cursor.entries[parent as usize];
            if self.entries.remove_references(entry, num_removed) != 0 {
                break;
            }
            let table = cursor.entry().align_down(PAGE_SIZE);
            self.entries.write(entry, Entry::EMPTY);
            cursor.level = parent;
            free_table(self, table);
            has_removed_table = true;
            num_removed = 1;
        }
        has_removed_table
    }

    /// Removes everything from the table of a process, with the references to the
    /// pages. The process has ended, so no core uses the table.
    #[doc(alias = "Finalize")]
    pub fn clear(&mut self) {
        self.note_updated();
        let manager = self.memory.manager();
        let close =
            |(start, size): (PhysicalAddress, usize)| manager.close(start, size / PAGE_SIZE);
        // Neighboring pages are closed together, because that is faster.
        let mut pages: Option<(PhysicalAddress, usize)> = None;
        let (mut cursor, mut block) = self.find(ProcessAddress::NULL);
        loop {
            if let Some(start) = block.address {
                if manager.contains(start, PAGE_SIZE) {
                    match &mut pages {
                        Some((first, size)) if *first + *size == start => *size += block.size,
                        _ => {
                            let old = pages.replace((start, block.size));
                            old.map(close);
                        }
                    }
                }
                self.remove(&mut cursor, |this, table| this.resource.free_table(table));
            }
            match self.table.advance(&self.entries, &mut cursor) {
                Some(next) => block = next,
                None => break,
            }
        }
        pages.map(close);
        self.entries.linear.clear_page(self.table.root());
    }

    /// Unmaps pages, which must all be mapped, and removes the reference that the
    /// table has to each of them.
    #[doc(alias = "OperationType_Unmap")]
    pub fn unmap(
        &mut self,
        address: ProcessAddress,
        num_pages: usize,
        can_reuse: bool,
    ) -> Result<(), Error> {
        cpu::synchronize_data();
        self.separate(address, num_pages, can_reuse)?;
        let mut closed = OpenPages::adopt(PageGroup::new(self.resource));
        self.unmap_all(address, num_pages, false, |this, start, num_pages| {
            if this.memory.manager().contains(start, PAGE_SIZE) {
                this.close(&mut closed, start, num_pages);
            }
        });
        Ok(())
    }

    /// Undoes a mapping that has failed after some of the pages. The table has no
    /// references to them yet.
    fn unmap_partial(&mut self, address: ProcessAddress, num_pages: usize) {
        cpu::synchronize_data();
        self.unmap_all(address, num_pages, true, |_, _, _| ());
    }

    /// Removes all blocks and calls `removed` with the pages of each.
    fn unmap_all(
        &mut self,
        address: ProcessAddress,
        num_pages: usize,
        is_partial: bool,
        mut removed: impl FnMut(&mut Self, PhysicalAddress, usize),
    ) {
        let mut next = address;
        let mut remaining = num_pages * PAGE_SIZE;
        let mut found = self.table.find(&self.entries, address);
        let (cursor, block) = found.as_mut().expect("the address is in the table");
        loop {
            let size = if let Some(physical) = block.address {
                if block.size > remaining {
                    assert!(is_partial);
                    *block = self
                        .separate_at(cursor, *block, next, remaining, true)
                        .expect("the tables of the mapping can be used again");
                }
                let has_removed_table = self.remove(cursor, |this, table| {
                    this.note_updated();
                    this.free_table(table);
                });
                removed(self, physical, block.size / PAGE_SIZE);
                if has_removed_table {
                    let level_size = cursor.level.block_size();
                    let end = self.table.address_of(cursor) + level_size;
                    let size = end.align_down(level_size) - next;
                    assert!(size >= block.size);
                    size.min(remaining)
                } else {
                    block.size
                }
            } else {
                assert!(is_partial, "all pages are mapped");
                (block.size - next.offset_in(block.size)).min(remaining)
            };
            next += size;
            remaining -= size;
            if remaining == 0 {
                break;
            }
            *block = self.advance(cursor);
        }
        if self.table.is_kernel() && num_pages == 1 {
            self.entries.note_kernel_page_updated(address);
        } else {
            self.note_updated();
        }
    }

    /// Removes the references to pages now or together with others at the end.
    fn close(
        &mut self,
        closed: &mut OpenPages<PageGroup>,
        start: PhysicalAddress,
        num_pages: usize,
    ) {
        if closed.add(start, num_pages).is_err() {
            // Others can get the pages when they are closed, so no core may use the
            // old entries anymore.
            self.note_updated();
            self.memory.manager().close(start, num_pages);
            *closed = OpenPages::adopt(PageGroup::new(self.resource));
        }
    }

    /// Maps pages with blocks of one size. Nothing may be there before.
    ///
    /// After an error, the pages in front of the one that failed are still mapped.
    #[doc(alias = "Map")]
    fn map_blocks(
        &mut self,
        start: ProcessAddress,
        physical: PhysicalAddress,
        num_pages: usize,
        size: usize,
        options: &BlockOptions,
    ) -> Result<(), Error> {
        use page_table::DisableMerge;

        let attributes = options.attributes;
        let mut disable_merge = DisableMerge::empty();
        disable_merge.set(DisableMerge::HEAD, options.disable_head_merge);
        let mut address = start;
        let mut physical = physical;
        let mut remaining = num_pages;
        let (mut cursor, mut block) = self.find(start);
        loop {
            assert_eq!(block.address, None, "the pages are in use");
            let mut entry_size = block.size;
            while entry_size > size {
                let table = self
                    .allocate_table(options.can_reuse)
                    .inspect_err(|_| self.remove_empty_tables(&mut cursor))?;
                self.entries.order_writes();
                let entry = Entry::table(table, self.table.is_kernel(), true, 0);
                self.entries.write(cursor.entry(), entry);
                if let Some(parent) = cursor.parent() {
                    self.entries.add_references(parent, 1);
                }
                let level = cursor.level.child().expect("a page is small enough");
                let index = level.index_of(address.get());
                cursor.entries[level as usize] = table + index * size_of::<Entry>();
                cursor.level = level;
                entry_size = level.block_size();
            }

            let level = cursor.level;
            let first = cursor.entry();
            let num_left = if level == Level::L1 {
                let end = self.table.root() + self.table.num_l1_entries() * size_of::<Entry>();
                (end - first) / size_of::<Entry>()
            } else {
                BLOCKS_PER_TABLE - first.offset_in(PAGE_SIZE) / size_of::<Entry>()
            };
            let pages_per_entry = entry_size / PAGE_SIZE;
            let num_mapped = remaining.min(num_left * pages_per_entry);
            let count = num_mapped / pages_per_entry;
            let is_contiguous = size >= BLOCKS_PER_CONTIGUOUS_BLOCK * entry_size;
            let blocks = (0..count).map(|index| {
                let page = physical + index * entry_size;
                let entry = Entry::block(page, level, attributes, disable_merge, is_contiguous);
                disable_merge.remove(DisableMerge::HEAD);
                entry
            });
            self.entries.write_all(first, blocks);
            if let Some(parent) = cursor.parent() {
                self.entries.add_references(parent, count);
            }
            let last_count = if is_contiguous {
                BLOCKS_PER_CONTIGUOUS_BLOCK
            } else {
                1
            };
            cursor.is_contiguous = is_contiguous;
            cursor.entries[level as usize] = first + (count - last_count) * size_of::<Entry>();

            address += num_mapped * PAGE_SIZE;
            physical += num_mapped * PAGE_SIZE;
            remaining -= num_mapped;
            if remaining == 0 {
                break;
            }
            block = self.advance(&mut cursor);
        }
        self.entries.order_writes();
        Ok(())
    }

    /// Removes tables without entries, from the one that contains the cursor
    /// upwards.
    fn remove_empty_tables(&mut self, cursor: &mut Cursor) {
        while let Some(parent) = cursor.level.parent() {
            let entry = cursor.entries[parent as usize];
            if self.entries.read(entry).table_references() != 0 {
                break;
            }
            let table = cursor.entry().align_down(PAGE_SIZE);
            self.entries.write(entry, Entry::EMPTY);
            cursor.level = parent;
            if let Some(parent) = cursor.parent() {
                self.entries.remove_references(parent, 1);
            }
            self.note_updated();
            self.free_table(table);
        }
    }

    /// Makes sure that no core is in the middle of a switch to another thread.
    fn wait_for_schedulers(&self) {
        drop(sched::lock());
    }

    fn prepare_map(&self, properties: &Properties, can_reuse: bool) -> BlockOptions {
        if properties.memory_type != MemoryType::Normal {
            self.wait_for_schedulers();
        }
        BlockOptions {
            attributes: self.attributes(properties),
            disable_head_merge: properties.merging == Merging::DISABLE_HEAD,
            can_reuse,
        }
    }

    /// Maps pages that are next to each other, and adds a reference to each if they
    /// are from a pool.
    #[doc(alias = "OperationType_Map", alias = "MapContiguous")]
    pub fn map(
        &mut self,
        address: ProcessAddress,
        physical: PhysicalAddress,
        num_pages: usize,
        properties: &Properties,
        can_reuse: bool,
    ) -> Result<(), Error> {
        let options = self.prepare_map(properties, can_reuse);
        self.map_aligned(address, physical, num_pages, &options)
            .inspect_err(|_| self.unmap_partial(address, num_pages))?;
        self.merge(address, num_pages);
        if self.memory.manager().contains(physical, PAGE_SIZE) {
            self.memory.manager().open(physical, num_pages);
        }
        Ok(())
    }

    /// Maps pages with blocks that are as large as possible.
    fn map_aligned(
        &mut self,
        start: ProcessAddress,
        physical: PhysicalAddress,
        num_pages: usize,
        options: &BlockOptions,
    ) -> Result<(), Error> {
        // A block of a size is possible if this is a multiple of it.
        let distance = start.get().wrapping_sub(physical.get());
        let mut address = start;
        let mut physical = physical;
        let mut remaining = num_pages;
        let mut options = *options;
        let mut map = |this: &mut Self, num_pages: usize, size: usize| {
            this.map_blocks(address, physical, num_pages, size, &options)?;
            options.disable_head_merge = false;
            address += num_pages * PAGE_SIZE;
            physical += num_pages * PAGE_SIZE;
            Ok(())
        };
        if num_pages * PAGE_SIZE < CONTIGUOUS_PAGE_SIZE {
            return map(self, num_pages, PAGE_SIZE);
        }

        // Maps what is in front of the first larger block, for growing sizes.
        let mut size = CONTIGUOUS_PAGE_SIZE;
        let mut next = start;
        while distance.is_multiple_of(size as u64) {
            let num_pages = (size - next.offset_in(size)) % size / PAGE_SIZE;
            if num_pages + size / PAGE_SIZE > remaining {
                break;
            }
            if num_pages > 0 {
                map(self, num_pages, smaller_block_size(size))?;
                next += num_pages * PAGE_SIZE;
                remaining -= num_pages;
            }
            if size == Level::L1.block_size() {
                break;
            }
            size = larger_block_size(size);
        }
        while remaining > 0 {
            size = smaller_block_size(size);
            let num_pages = remaining - remaining % (size / PAGE_SIZE);
            if num_pages > 0 {
                map(self, num_pages, size)?;
                remaining -= num_pages;
            }
        }
        Ok(())
    }

    /// Maps the pages of a group, with a reference to each. They have no references
    /// yet if `is_first` is set.
    #[doc(
        alias = "OperationType_MapGroup",
        alias = "OperationType_MapFirstGroup"
    )]
    pub fn map_group(
        &mut self,
        address: ProcessAddress,
        group: &PageGroup,
        num_pages: usize,
        properties: &Properties,
        is_first: bool,
        can_reuse: bool,
    ) -> Result<(), Error> {
        debug_assert_eq!(group.num_pages(), num_pages);
        let options = self.prepare_map(properties, can_reuse);
        let pages = if is_first {
            group.open_first()
        } else {
            group.open()
        };
        self.map_group_aligned(address, group, num_pages, &options)
            .inspect_err(|_| self.unmap_partial(address, num_pages))?;
        self.merge(address, num_pages);
        pages.leave_open();
        Ok(())
    }

    fn map_group_aligned(
        &mut self,
        start: ProcessAddress,
        group: &PageGroup,
        num_pages: usize,
        options: &BlockOptions,
    ) -> Result<(), Error> {
        if num_pages * PAGE_SIZE < CONTIGUOUS_PAGE_SIZE {
            let mut address = start;
            let mut options = *options;
            for block in group.blocks() {
                self.map_blocks(address, block.start, block.num_pages, PAGE_SIZE, &options)?;
                options.disable_head_merge = false;
                address += block.size();
            }
            return Ok(());
        }
        let mut space = Pieces::new(start.get(), num_pages, Level::L1.block_size());
        for block in group.blocks() {
            let mut pages = Pieces::new(block.start.get(), block.num_pages, space.alignment());
            space.set_alignment(pages.alignment());
            let mut remaining = block.num_pages;
            while remaining > 0 {
                let Some((mut physical, mut num_left)) = pages.take(None) else {
                    let alignment = smaller_block_size(pages.alignment());
                    pages.set_alignment(alignment);
                    space.set_alignment(alignment);
                    continue;
                };
                while num_left > 0 {
                    let Some((address, count)) = space.take(Some(num_left)) else {
                        let alignment = smaller_block_size(space.alignment());
                        pages.set_alignment(alignment);
                        space.set_alignment(alignment);
                        continue;
                    };
                    // The order is not known here, so each piece can be the first.
                    self.map_blocks(
                        ProcessAddress::new(address),
                        PhysicalAddress::new(physical),
                        count,
                        space.alignment(),
                        options,
                    )?;
                    physical += (count * PAGE_SIZE) as u64;
                    num_left -= count;
                    remaining -= count;
                }
            }
        }
        Ok(())
    }

    /// Merges the block at a cursor with its neighbors as often as possible.
    fn merge_at(&mut self, cursor: &mut Cursor) -> bool {
        let mut has_merged = false;
        while let Some(table) = PageTable::merge(&mut self.entries, cursor) {
            if let Some(table) = table {
                self.entries.linear.clear_page(table);
                self.free_table(table);
            }
            has_merged = true;
        }
        has_merged
    }

    /// Merges the first and the last block of a range with their neighbors.
    #[doc(alias = "MergePages")]
    fn merge(&mut self, address: ProcessAddress, num_pages: usize) {
        let (mut cursor, first) = self.find(address);
        assert!(first.address.is_some());
        self.merge_at(&mut cursor);
        if num_pages > 1 {
            let (mut cursor, last) = self.find(address + (num_pages - 1) * PAGE_SIZE);
            assert!(last.address.is_some());
            self.merge_at(&mut cursor);
        }
    }

    /// Splits the block at a cursor until the part with `address` is not larger
    /// than `size`.
    #[doc(alias = "SeparatePagesImpl")]
    fn separate_at(
        &mut self,
        cursor: &mut Cursor,
        mut block: Block,
        address: ProcessAddress,
        size: usize,
        can_reuse: bool,
    ) -> Result<Block, Error> {
        while block.size > size {
            let table = if cursor.is_contiguous {
                None
            } else {
                let table = self.allocate_table(can_reuse);
                Some(table.inspect_err(|_| {
                    self.merge_at(cursor);
                })?)
            };
            block = self
                .table
                .separate(&mut self.entries, cursor, address, table);
        }
        Ok(block)
    }

    /// Splits blocks so that a range has its own ones.
    #[doc(alias = "OperationType_Separate", alias = "SeparatePages")]
    pub fn separate(
        &mut self,
        address: ProcessAddress,
        num_pages: usize,
        can_reuse: bool,
    ) -> Result<(), Error> {
        let size = num_pages * PAGE_SIZE;
        let alignment = |address: ProcessAddress| {
            let alignment = 1usize.checked_shl(address.get().trailing_zeros());
            alignment.map_or(size, |alignment| alignment.min(size))
        };
        let (mut first, block) = self.find(address);
        assert!(block.address.is_some(), "the pages are in the table");
        self.separate_at(&mut first, block, address, alignment(address), can_reuse)?;
        if num_pages > 1 {
            let end = address + size;
            let last = end - PAGE_SIZE;
            let (mut cursor, block) = self.find(last);
            assert!(block.address.is_some(), "the pages are in the table");
            self.separate_at(&mut cursor, block, last, alignment(end), can_reuse)
                .inspect_err(|_| {
                    self.merge_at(&mut first);
                })?;
        }
        Ok(())
    }

    /// Changes the properties of pages, which must all be in the table.
    #[doc(alias = "OperationType_ChangePermissions")]
    pub fn change(
        &mut self,
        address: ProcessAddress,
        num_pages: usize,
        properties: &Properties,
        refresh: Refresh,
        can_reuse: bool,
    ) -> Result<(), Error> {
        let attributes = self.attributes(properties);
        cpu::synchronize_data();
        self.separate(address, num_pages, can_reuse)?;
        let mut apply = |attributes, should_flush, should_merge| {
            self.apply(
                address,
                num_pages,
                attributes,
                properties.merging,
                should_flush,
                should_merge,
            );
        };
        if refresh == Refresh::No {
            apply(attributes, false, false);
            self.note_updated();
        } else {
            apply(attributes.with_mapped(false), false, true);
            self.note_updated();
            self.wait_for_schedulers();
            self.apply(
                address,
                num_pages,
                attributes,
                properties.merging,
                refresh == Refresh::AndFlush,
                false,
            );
            self.entries.order_writes();
        }
        self.merge(address, num_pages);
        Ok(())
    }

    #[doc(alias = "ApplyEntryTemplate")]
    fn apply(
        &mut self,
        start: ProcessAddress,
        num_pages: usize,
        attributes: Attributes,
        merging: Merging,
        should_flush: bool,
        should_merge: bool,
    ) {
        use page_table::DisableMerge;

        let end = start + num_pages * PAGE_SIZE;
        let merges_body = merging.contains(Merging::ENABLE_AND_MERGE_HEAD_BODY_TAIL);
        let mut has_enabled_merge = false;
        let mut address = start;
        let (mut cursor, mut block) = self.find(start);
        loop {
            let physical = block.address.expect("the pages are in the table");
            let block_end = address + block.size;
            assert!(physical.is_aligned(block.size) && block_end <= end);
            let is_first = address == start;
            let is_last = block_end == end;

            let old = block.disable_merge;
            let mut new = DisableMerge::empty();
            new.set(
                DisableMerge::HEAD,
                old.contains(DisableMerge::HEAD)
                    || (merging.contains(Merging::DISABLE_HEAD) && is_first),
            );
            let mut keep = |flag, disable, enable, is_edge| {
                let is_set = if is_edge && merging.contains(disable) {
                    true
                } else if is_edge && merging.contains(enable) {
                    false
                } else {
                    has_enabled_merge |= !is_edge && merges_body && old.contains(flag);
                    !merges_body && old.contains(flag)
                };
                new.set(flag, is_set);
            };
            keep(
                DisableMerge::HEAD_AND_BODY,
                Merging::DISABLE_HEAD_AND_BODY,
                Merging::ENABLE_HEAD_AND_BODY,
                is_first,
            );
            keep(
                DisableMerge::TAIL,
                Merging::DISABLE_TAIL,
                Merging::ENABLE_TAIL,
                is_last,
            );

            if should_flush && self.memory.manager().contains(physical, PAGE_SIZE) {
                let linear = self.entries.linear.virtual_address(physical);
                cache::flush(linear, block.size);
            }

            let count = if cursor.is_contiguous {
                BLOCKS_PER_CONTIGUOUS_BLOCK
            } else {
                1
            };
            let level = cursor.level;
            let is_contiguous = cursor.is_contiguous;
            let blocks = (0..count).map(|index| {
                let page = physical + index * level.block_size();
                let entry = Entry::block(page, level, attributes, new, is_contiguous);
                new.remove(DisableMerge::HEAD);
                entry
            });
            self.entries.write_all(cursor.entry(), blocks);

            let can_merge =
                (should_merge || has_enabled_merge) && block.size < Level::L1.block_size() && {
                    // Only when this was the last part of a larger block in the range.
                    let size = larger_block_size(block.size);
                    let first = address.align_down(size);
                    block_end.is_aligned(size) && start <= first && first + size < end
                };
            if can_merge && self.merge_at(&mut cursor) {
                (cursor, block) = self.find(address);
                let physical = block.address.expect("the pages are in the table");
                address += block.size - physical.offset_in(block.size);
            } else {
                address = block_end;
            }
            if address >= end {
                break;
            }
            block = self.advance(&mut cursor);
        }
    }
}

impl Drop for Updater<'_> {
    #[doc(alias = "FinalizeUpdate")]
    fn drop(&mut self) {
        while let Some(table) = self.take_unused_table() {
            self.resource.free_table(table);
        }
    }
}
