// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Memory that a process lends to another one for the time of a message.
//!
//! The receiver gets the same pages, and the sender cannot write to them until the
//! end, or not even read them if the receiver can write. A page at one of the ends
//! that is only partly in the buffer would show the receiver too much. So it gets
//! a new page instead, with a copy of the part that is in the buffer.

use core::iter;

use ams_kern_core::address::{PAGE_SIZE, PhysicalAddress, ProcessAddress};
use ams_kern_core::memory::{Attribute, DisableMerge, Permission, State};
use ams_kern_core::resource::Resource;
use ams_results::{Error, svc};

use super::mapping::{NO_MERGE_CHANGE, block};
use super::update::{BLOCK_SIZES, Merging, Properties, Refresh, Updater};
use super::walk::Runs;
use super::{Expected, LockedPair, LockedTable, Region, Table};
use crate::blocks::{FreeArea, MAX_SPARE_BLOCKS, MemoryBlock};
use crate::pages::group::OpenRange;

/// The pages of a buffer, which can start and end inside of a page.
#[derive(Clone, Copy, Debug)]
struct BufferPages {
    all: Region,
    /// The pages that are completely in the buffer.
    inner: Region,
}

impl BufferPages {
    fn new(address: ProcessAddress, size: usize) -> Self {
        let end = address + size;
        let start = address.align_up(PAGE_SIZE);
        Self {
            all: Region {
                start: address.align_down(PAGE_SIZE),
                end: end.align_up(PAGE_SIZE),
            },
            inner: Region {
                start,
                end: end.align_down(PAGE_SIZE).max(start),
            },
        }
    }

    /// Returns the size of the pages that are not lent, but copied.
    fn copied_size(&self) -> usize {
        self.all.size() - self.inner.size()
    }
}

/// Returns which flag memory needs to be lent as `state`, and whether a device can
/// use it at the same time.
fn requirements(state: State) -> Result<(State, bool), Error> {
    match state {
        State::IPC => Ok((State::CAN_USE_IPC, false)),
        State::NON_SECURE_IPC => Ok((State::CAN_USE_NON_SECURE_IPC, true)),
        State::NON_DEVICE_IPC => Ok((State::CAN_USE_NON_DEVICE_IPC, true)),
        _ => Err(svc::INVALID_COMBINATION),
    }
}

/// Returns what the sender keeps while the receiver has `permission`.
fn lender_permission(permission: Permission) -> Permission {
    if permission == Permission::USER_READ_WRITE {
        Permission::KERNEL_READ_WRITE | Permission::NOT_MAPPED
    } else {
        Permission::USER_READ
    }
}

/// Returns how many more buffers end where a block ends than the receivers have
/// given back.
fn num_locks_at_end(block: &MemoryBlock, next: Option<&MemoryBlock>) -> i32 {
    let next = next.map_or(0, |next| {
        i32::from(next.ipc_disable_merge_count) - i32::from(next.ipc_lock_count)
    });
    i32::from(block.ipc_lock_count) + next
}

/// Lent memory between two places where the permissions change.
#[derive(Clone, Copy, Debug)]
struct Section {
    start: ProcessAddress,
    size: usize,
    permission: Permission,
    original_permission: Permission,
    is_changed: bool,
    /// Whether the original permission comes back after this lock.
    is_last_lock: bool,
}

impl Section {
    fn new(block: MemoryBlock) -> Self {
        let is_changed = block.permission != block.original_permission;
        Self {
            start: block.address,
            size: block.size,
            permission: block.permission,
            original_permission: block.original_permission,
            is_changed,
            is_last_lock: is_changed && block.ipc_lock_count == 1,
        }
    }

    fn is_like(&self, next: &Self) -> bool {
        self.is_changed == next.is_changed
            && self.is_last_lock == next.is_last_lock
            && self.original_permission == next.original_permission
    }

    fn change(
        &self,
        updater: &mut Updater<'_>,
        permission: Permission,
        merging: Merging,
        can_reuse: bool,
    ) -> Result<(), Error> {
        let properties = Properties::new(permission, merging);
        let num_pages = self.size / PAGE_SIZE;
        updater.change(self.start, num_pages, &properties, Refresh::No, can_reuse)
    }
}

/// A buffer in the table of the sender.
struct Buffer<'a> {
    address: ProcessAddress,
    size: usize,
    /// The first page, if only a part of it is in the buffer.
    first: Option<PhysicalAddress>,
    inner: Option<Runs<'a>>,
    /// The last page, if only a part of it is in the buffer.
    last: Option<PhysicalAddress>,
}

/// A new mapping of several parts.
struct Mapping<'u, 'a> {
    updater: &'u mut Updater<'a>,
    permission: Permission,
    start: ProcessAddress,
    end: ProcessAddress,
}

impl Mapping<'_, '_> {
    fn add(&mut self, physical: PhysicalAddress, size: usize) -> Result<(), Error> {
        let merging = if self.end == self.start {
            Merging::DISABLE_HEAD
        } else {
            Merging::empty()
        };
        let properties = Properties::new(self.permission, merging);
        self.updater
            .map(self.end, physical, size / PAGE_SIZE, &properties, false)?;
        self.end += size;
        Ok(())
    }

    fn undo(&mut self) {
        if self.end != self.start {
            let num_pages = (self.end - self.start) / PAGE_SIZE;
            self.updater
                .unmap(self.start, num_pages, true)
                .expect("the tables of the mapping can be used again");
        }
    }
}

impl<'a> LockedTable<'a> {
    /// Takes the pages of a buffer away from the sender. Returns how many blocks
    /// the lock will need.
    #[doc(alias = "SetupForIpcClient")]
    #[inline(never)]
    fn lend(
        &self,
        updater: &mut Updater<'_>,
        address: ProcessAddress,
        size: usize,
        permission: Permission,
        state: State,
    ) -> Result<usize, Error> {
        self.table.expect_contains(address, size)?;
        let (flag, allows_devices) = requirements(state)?;
        let mut allowed = Attribute::PERMISSION_LOCKED | Attribute::IPC_LOCKED;
        allowed.set(Attribute::DEVICE_SHARED, allows_devices);
        let expected = Expected::flags(flag)
            .permission(permission, permission)
            .attribute(!allowed, Attribute::empty());

        let BufferPages { all, inner } = BufferPages::new(address, size);
        let kept = lender_permission(permission);
        let mut lent_size = 0;
        let mut num_blocks = 0;
        let mut lend = |block: MemoryBlock| {
            expected.check(&block)?;
            let start = block.address.max(inner.start);
            let end = block.end_address().min(inner.end);
            if start >= end {
                return Ok(());
            }
            num_blocks += usize::from(block.address < inner.start);
            num_blocks += usize::from(inner.end < block.end_address());
            if block.permission & Permission::IPC_LOCK_CHANGE_MASK != kept {
                let mut merging = Merging::empty();
                merging.set(Merging::DISABLE_HEAD_AND_BODY, block.address <= inner.start);
                merging.set(Merging::DISABLE_TAIL, end == inner.end);
                let properties = Properties::new(kept, merging);
                let num_pages = (end - start) / PAGE_SIZE;
                updater.change(start, num_pages, &properties, Refresh::No, false)?;
            }
            lent_size += end - start;
            Ok(())
        };
        let result = self
            .blocks_in(all.start, all.size())
            .try_for_each(&mut lend);
        if let Err(error) = result {
            self.undo_lend(updater, Region::new(inner.start, lent_size), kept);
            return Err(error);
        }
        Ok(num_blocks)
    }

    /// Gives the sender its pages back that are not locked yet.
    #[doc(alias = "CleanupForIpcClientOnServerSetupFailure")]
    fn undo_lend(&self, updater: &mut Updater<'_>, pages: Region, kept: Permission) {
        if pages.is_empty() {
            return;
        }
        let mask = Permission::IPC_LOCK_CHANGE_MASK;
        for block in self.blocks_in(pages.start, pages.size()) {
            let start = block.address.max(pages.start);
            let end = block.end_address().min(pages.end);
            let old = if block.ipc_lock_count == 0 {
                block.permission
            } else {
                block.original_permission
            };
            let has_changed = block.permission & mask != kept;
            let is_at_edge = end == pages.end || block.address <= pages.start;
            if old & mask == kept || !(is_at_edge || has_changed) {
                continue;
            }
            let can_merge_head = if block.address == pages.start {
                let others = DisableMerge::LOCKED | DisableMerge::IPC_LEFT;
                !block.disable_merge.intersects(others)
            } else {
                block.address < pages.start
            };
            let next = self.state.blocks.find(block.end_address());
            let can_merge_tail =
                block.end_address() == pages.end && num_locks_at_end(&block, next.as_ref()) == 0;
            let mut merging = Merging::empty();
            merging.set(Merging::ENABLE_HEAD_AND_BODY, can_merge_head);
            merging.set(Merging::ENABLE_TAIL, can_merge_tail);
            let properties = Properties::new(block.permission, merging);
            let num_pages = (end - start) / PAGE_SIZE;
            updater
                .change(start, num_pages, &properties, Refresh::No, true)
                .expect("the pages are separate already");
        }
    }

    fn buffer(&self, address: ProcessAddress, size: usize) -> Buffer<'a> {
        let BufferPages { all, inner } = BufferPages::new(address, size);
        let page = |address| {
            let page = self.physical_address(address);
            page.expect("memory that can be lent has pages")
        };
        Buffer {
            address,
            size,
            first: (all.start < inner.start).then(|| page(all.start)),
            inner: (!inner.is_empty()).then(|| self.runs(inner.start, inner.size())),
            last: (inner.end < all.end).then(|| page(inner.end)),
        }
    }

    /// Finds a place for the pages of a buffer where large blocks can stay large.
    #[inline(never)]
    fn find_place_for_buffer(&self, size: usize, pages: Region) -> Result<ProcessAddress, Error> {
        let region = self.table.regions.alias;
        if size >= region.size() {
            return Err(svc::OUT_OF_ADDRESS_SPACE);
        }
        let start = BLOCK_SIZES.iter().rev().find_map(|&alignment| {
            let area = FreeArea {
                num_pages: pages.size() / PAGE_SIZE,
                alignment,
                offset: pages.start.offset_in(alignment),
                guard_pages: self.table.num_guard_pages(),
            };
            self.find_free_area(&region, &area)
        });
        start.ok_or(svc::OUT_OF_ADDRESS_SPACE)
    }

    /// Maps the buffer of a sender at `start` in the table of the receiver.
    #[doc(alias = "SetupForIpcServer")]
    #[inline(never)]
    fn borrow_buffer(
        &mut self,
        buffer: &mut Buffer<'_>,
        start: ProcessAddress,
        permission: Permission,
        state: State,
        has_content: bool,
    ) -> Result<ProcessAddress, Error> {
        let table = self.table;
        let pages = BufferPages::new(buffer.address, buffer.size);
        let BufferPages { all, inner } = pages;
        let num_pages = all.size() / PAGE_SIZE;
        debug_assert!(table.can_contain(start, all.size(), state.user_state()));

        let mut spare = self.spare_blocks(MAX_SPARE_BLOCKS)?;
        let mut updater = self.updater();
        let reservation = table.reserve_memory(pages.copied_size())?;
        let replace = |page: PhysicalAddress| {
            let new = OpenRange::allocate_page(table.memory, table.placement);
            new.map(|new| (page, new)).ok_or(svc::OUT_OF_MEMORY)
        };
        let first = buffer.first.map(replace).transpose()?;
        let last = buffer.last.map(replace).transpose()?;

        let copy = |old: PhysicalAddress, new: &OpenRange, offset: usize, size: usize| {
            let linear = table.memory.linear();
            let new = new.pages().start;
            linear.fill(new, PAGE_SIZE, table.fill.ipc);
            if has_content {
                linear.copy(new + offset, old + offset, size);
            }
            new
        };
        let mut mapping = Mapping {
            updater: &mut updater,
            permission,
            start,
            end: start,
        };
        let mut map = || {
            if let Some((old, new)) = &first {
                let size = buffer.size.min(inner.start - buffer.address);
                let offset = buffer.address.offset_in(PAGE_SIZE);
                mapping.add(copy(*old, new, offset, size), PAGE_SIZE)?;
            }
            for run in buffer.inner.iter_mut().flatten() {
                let physical = run.start.expect("memory that can be lent has pages");
                mapping.add(physical, run.size)?;
            }
            if let Some((old, new)) = &last {
                let size = buffer.address + buffer.size - inner.end;
                mapping.add(copy(*old, new, 0, size), PAGE_SIZE)?;
            }
            Ok(())
        };
        if let Err(error) = map() {
            mapping.undo();
            return Err(error);
        }
        self.state.blocks.update(
            &mut spare,
            start,
            num_pages,
            &block(state, permission),
            DisableMerge::NORMAL,
            NO_MERGE_CHANGE,
        );
        reservation.commit();
        Ok(start + buffer.address.offset_in(PAGE_SIZE))
    }

    fn sections(&self, pages: Region) -> impl Iterator<Item = Section> + use<'_> {
        let blocks = self.blocks_in(pages.start, pages.size());
        let mut blocks = blocks.map(Section::new).peekable();
        iter::from_fn(move || {
            let mut section = blocks.next()?;
            while let Some(next) = blocks.next_if(|next| section.is_like(next)) {
                section.size += next.size;
                section.permission = next.permission;
            }
            Some(section)
        })
    }

    /// Gives the sender back what it can do with its pages.
    fn end_lend(&self, updater: &mut Updater<'_>, pages: Region) -> Result<(), Error> {
        let blocks = &self.state.blocks;
        let first = blocks.find(pages.start).expect("the range has blocks");
        let is_first = first.ipc_disable_merge_count == 1
            && !first.disable_merge.contains(DisableMerge::LOCKED);
        let last = blocks.find(pages.end - 1).expect("the range has blocks");
        let next = blocks.find(last.end_address());
        let is_last = num_locks_at_end(&last, next.as_ref()) == 1;

        let mut merging = Merging::empty();
        merging.set(Merging::ENABLE_HEAD_AND_BODY, is_first);
        let mut done = 0;
        let mut sections = self.sections(pages).peekable();
        while let Some(section) = sections.next() {
            if sections.peek().is_none() {
                merging.set(Merging::ENABLE_TAIL, is_last);
            }
            if section.is_changed && (section.is_last_lock || !merging.is_empty()) {
                let permission = if section.is_last_lock {
                    section.original_permission
                } else {
                    section.permission
                };
                section
                    .change(updater, permission, merging, false)
                    .inspect_err(|_| {
                        self.undo_end_lend(updater, Region::new(pages.start, done), is_first);
                    })?;
            }
            done += section.size;
            merging = Merging::empty();
        }
        Ok(())
    }

    fn undo_end_lend(&self, updater: &mut Updater<'_>, pages: Region, is_first: bool) {
        if pages.is_empty() {
            return;
        }
        let mut is_first = is_first;
        for section in self.sections(pages) {
            if section.is_changed && (section.is_last_lock || is_first) {
                let mut merging = Merging::empty();
                merging.set(Merging::ENABLE_AND_MERGE_HEAD_BODY_TAIL, is_first);
                section
                    .change(updater, section.permission, merging, true)
                    .expect("the pages are separate already");
            }
            is_first = false;
        }
    }
}

impl Table {
    /// Lends a buffer of `sender` to this process, and returns where it is.
    ///
    /// `permission` is for reading or for both reading and writing, and `state` is
    /// one of the three for messages. With `has_content`, the receiver also sees
    /// what is in pages that are only partly in the buffer.
    #[doc(alias = "SetupForIpc")]
    #[inline(never)]
    pub fn borrow_from(
        &self,
        sender: &Self,
        address: ProcessAddress,
        size: usize,
        permission: Permission,
        state: State,
        has_content: bool,
    ) -> Result<ProcessAddress, Error> {
        let mut tables = LockedPair::new(sender, self);
        let mut updater = tables.first.updater();
        let num_blocks = tables
            .first
            .lend(&mut updater, address, size, permission, state)?;
        let BufferPages { all, inner: pages } = BufferPages::new(address, size);
        let kept = lender_permission(permission);
        let spare = tables.first.spare_blocks(num_blocks);
        let borrowed = spare.as_ref().map_err(|error| *error).and_then(|_| {
            let start = tables.second_mut().find_place_for_buffer(size, all)?;
            let mut buffer = tables.first.buffer(address, size);
            let receiver = tables.second_mut();
            receiver.borrow_buffer(&mut buffer, start, permission, state, has_content)
        });
        let borrowed =
            borrowed.inspect_err(|_| tables.first.undo_lend(&mut updater, pages, kept))?;
        let mut spare = spare?;
        if !pages.is_empty() {
            tables.first.state.blocks.update_lock(
                &mut spare,
                pages.start,
                pages.size() / PAGE_SIZE,
                MemoryBlock::lock_for_ipc,
                kept,
            );
        }
        Ok(borrowed)
    }

    /// Removes a buffer that this process has borrowed.
    #[doc(alias = "CleanupForIpcServer")]
    pub fn unmap_borrowed(
        &self,
        address: ProcessAddress,
        size: usize,
        state: State,
    ) -> Result<(), Error> {
        self.expect_contains(address, size)?;
        let mut table = self.lock();
        let expected = Expected::exactly(state)
            .permission(Permission::USER_READ, Permission::USER_READ)
            .no_attributes();
        let common = table.check(address, size, &expected)?;
        let mut spare = table.spare_blocks(common.num_blocks)?;
        let pages = BufferPages::new(address, size);
        let num_pages = pages.all.size() / PAGE_SIZE;
        table.updater().unmap(pages.all.start, num_pages, false)?;
        table.mark_free(&mut spare, pages.all.start, num_pages);
        let copied_size = pages.copied_size() as i64;
        self.limit().release(Resource::PhysicalMemory, copied_size);
        Ok(())
    }

    /// Ends the time in which this process has lent a buffer.
    ///
    /// # Panics
    ///
    /// Panics if the buffer is not lent.
    #[doc(alias = "CleanupForIpcClient")]
    pub fn end_lend(
        &self,
        address: ProcessAddress,
        size: usize,
        state: State,
    ) -> Result<(), Error> {
        self.expect_contains(address, size)?;
        let pages = BufferPages::new(address, size).inner;
        if pages.is_empty() {
            return Ok(());
        }
        let (flag, allows_devices) = requirements(state)?;
        let mut tested = Attribute::UNCACHED | Attribute::LOCKED | Attribute::IPC_LOCKED;
        tested.set(Attribute::DEVICE_SHARED, !allows_devices);
        let expected = Expected::flags(flag).attribute(tested, Attribute::IPC_LOCKED);

        let mut table = self.lock();
        table
            .check_each(pages.start, pages.size(), &expected)
            .expect("lent memory stays as it is");
        let mut updater = table.updater();
        table.end_lend(&mut updater, pages)?;
        // The lock has split the blocks already.
        let mut spare = table.spare_blocks(0)?;
        table.state.blocks.update_lock(
            &mut spare,
            pages.start,
            pages.size() / PAGE_SIZE,
            MemoryBlock::unlock_for_ipc,
            Permission::empty(),
        );
        Ok(())
    }
}
