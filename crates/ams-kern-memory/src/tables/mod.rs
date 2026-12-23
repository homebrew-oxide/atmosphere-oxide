// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The page tables of the kernel and of processes.
//!
//! A page table has two parts that always change together: the entries that the
//! processor uses, and [memory blocks](crate::blocks) that say what each range is
//! for. Every operation first checks the blocks. That is what keeps processes from
//! getting access to memory in a way that they should not.
//!
//! # Locks
//!
//! An operation takes the locks of a table in this order. An operation on two
//! tables takes the lock of the one with the lower address first.
//!
//! 1. The lock for physical memory, which keeps the size of the heap the same.
//! 2. The lock for devices.
//! 3. The lock of the state.
//!
//! The locks of the pools and of the allocators for tables come after them.

#![forbid(unsafe_code)]

mod alias;
mod copy;
mod debug;
mod devices;
mod io;
mod ipc;
mod local;
mod locks;
mod mapping;
mod physical;
mod pieces;
mod process;
mod query;
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
mod simulated;
mod space;
mod stack;
#[cfg(test)]
mod tests;
mod update;
mod walk;

use core::cmp::Ordering;
use core::ptr;

use ams_kern_base::mutex::{LightMutex, LightMutexGuard};
use ams_kern_base::resource_limit::ResourceLimit;
use ams_kern_base::slab::KRef;
use ams_kern_core::address::{PAGE_SIZE, PhysicalAddress, ProcessAddress};
use ams_kern_core::memory::{Attribute, Permission, State};
use ams_kern_core::page_table::PageTable;
use ams_results::{Error, svc};
use ams_svc::MemoryState;

use crate::blocks::{BlockManager, FreeArea, MemoryBlock, SpareBlocks};
use crate::memory::KernelMemory;
use crate::pages::group::PageGroup;
use crate::pages::manager::{Placement, Pool};
use crate::resource::SystemResource;
use space::Regions;
use update::{Entries, Updater};
use walk::Runs;

pub use devices::MemoryRange;
pub use local::ThreadLocalPages;
pub use process::{ProcessPageTable, ProcessParameters};
pub use space::{AddressSpace, Region, RegionKind, RegionSizes};
pub use stack::KernelStack;

/// The pages between a mapping and its neighbors.
const NUM_GUARD_PAGES_OF_KERNEL: usize = 1;
const NUM_GUARD_PAGES_OF_PROCESS: usize = 4;

/// A page table and what it is used for.
///
/// The kernel has [one](KernelMemory::page_table), and each process has a
/// [`ProcessPageTable`].
#[derive(Debug)]
#[doc(alias = "KPageTableBase", alias = "KPageTable")]
pub struct Table {
    memory: &'static KernelMemory,
    resource: SystemResource,
    entries: PageTable,
    /// The number of the address space of a process.
    process_space: Option<u16>,
    regions: Regions,
    /// Pays for the memory of a process.
    limit: Option<KRef<ResourceLimit>>,
    placement: Placement,
    has_aslr: bool,
    fill: FillValues,
    /// Whether device address spaces can merge the memory with what is before it.
    merges_for_devices: bool,
    /// Whether devices can use memory that the process can execute.
    #[doc(alias = "m_allowed_exec_device_mapping")]
    shares_code_with_devices: bool,
    /// Held while the size of the heap or of mapped physical memory changes.
    #[doc(alias = "m_map_physical_memory_lock")]
    physical: LightMutex<()>,
    /// Held while devices get or lose memory.
    #[doc(alias = "m_device_map_lock")]
    devices: LightMutex<()>,
    #[doc(alias = "m_general_lock")]
    state: LightMutex<TableState>,
}

/// The content of new memory, which is only different from zero to find mistakes.
#[derive(Clone, Copy, Debug, Default)]
#[doc(alias = "MemoryFillValue")]
struct FillValues {
    heap: u8,
    ipc: u8,
}

impl FillValues {
    const DEBUG: Self = Self {
        heap: b'Z',
        ipc: b'Y',
    };
}

#[derive(Debug)]
struct TableState {
    blocks: BlockManager,
    heap_end: ProcessAddress,
    max_heap_size: usize,
    mapped_physical: usize,
    #[doc(alias = "m_mapped_unsafe_physical_memory")]
    mapped_unsafe: usize,
    mapped_insecure: usize,
}

/// A table whose state can change.
#[derive(Debug)]
struct LockedTable<'a> {
    table: &'a Table,
    state: LightMutexGuard<'a, TableState>,
}

/// Two tables whose state can change. They can also be the same one.
#[derive(Debug)]
struct LockedPair<'a> {
    first: LockedTable<'a>,
    /// `None` if the first one is also the second one.
    second: Option<LockedTable<'a>>,
}

impl<'a> LockedPair<'a> {
    #[doc(alias = "KScopedLightLockPair")]
    fn new(first: &'a Table, second: &'a Table) -> Self {
        match ptr::from_ref(first).cmp(&ptr::from_ref(second)) {
            Ordering::Less => {
                let first = first.lock();
                let second = Some(second.lock());
                Self { first, second }
            }
            Ordering::Equal => Self {
                first: first.lock(),
                second: None,
            },
            Ordering::Greater => {
                let second = Some(second.lock());
                let first = first.lock();
                Self { first, second }
            }
        }
    }

    fn second(&self) -> &LockedTable<'a> {
        self.second.as_ref().unwrap_or(&self.first)
    }

    fn second_mut(&mut self) -> &mut LockedTable<'a> {
        self.second.as_mut().unwrap_or(&mut self.first)
    }

    /// Unlocks the first table if it is not also the second one.
    #[doc(alias = "TryUnlockHalf")]
    fn into_second(self) -> LockedTable<'a> {
        self.second.unwrap_or(self.first)
    }
}

/// What each block of a range must be like: some bits, and the value that they must
/// have.
#[derive(Clone, Copy, Debug)]
pub struct Expected {
    state: (State, State),
    permission: (Permission, Permission),
    attribute: (Attribute, Attribute),
    /// Attributes that can be different in each block.
    ignored: Attribute,
}

impl Expected {
    #[doc(alias = "DefaultMemoryIgnoreAttr")]
    const DEFAULT_IGNORED: Attribute = Attribute::IPC_LOCKED.union(Attribute::DEVICE_SHARED);

    pub const ANY: Self = Self {
        state: (State::empty(), State::empty()),
        permission: (Permission::empty(), Permission::empty()),
        attribute: (Attribute::empty(), Attribute::empty()),
        ignored: Self::DEFAULT_IGNORED,
    };

    /// Nothing is there.
    pub const FREE: Self = Self::ANY.state(State::all(), State::FREE);

    /// Expects exactly this state.
    pub const fn exactly(state: State) -> Self {
        Self::ANY.state(State::all(), state)
    }

    /// Expects at least these flags.
    pub const fn flags(flags: State) -> Self {
        Self::ANY.state(flags, flags)
    }

    pub const fn state(self, mask: State, state: State) -> Self {
        Self {
            state: (mask, state),
            ..self
        }
    }

    pub const fn permission(self, mask: Permission, permission: Permission) -> Self {
        Self {
            permission: (mask, permission),
            ..self
        }
    }

    pub const fn attribute(self, mask: Attribute, attribute: Attribute) -> Self {
        Self {
            attribute: (mask, attribute),
            ..self
        }
    }

    /// Expects no attribute at all.
    pub const fn no_attributes(self) -> Self {
        self.attribute(Attribute::all(), Attribute::empty())
    }

    pub const fn ignoring(self, ignored: Attribute) -> Self {
        Self { ignored, ..self }
    }

    /// Also expects that the pages have reference counts.
    const fn counted(self) -> Self {
        let (mask, state) = self.state;
        let counted = State::REFERENCE_COUNTED;
        self.state(mask.union(counted), state.union(counted))
    }

    const fn counted_if(self, value: bool) -> Self {
        if value { self.counted() } else { self }
    }

    /// Also expects that the pages have no reference counts, unless it was already
    /// expected that they have.
    const fn not_counted(self) -> Self {
        let (mask, state) = self.state;
        self.state(mask.union(State::REFERENCE_COUNTED), state)
    }

    fn check(&self, block: &MemoryBlock) -> Result<(), Error> {
        let is_expected = block.state & self.state.0 == self.state.1
            && block.permission & self.permission.0 == self.permission.1
            && block.attribute & self.attribute.0 == self.attribute.1;
        if is_expected {
            Ok(())
        } else {
            Err(svc::INVALID_CURRENT_MEMORY)
        }
    }
}

/// What the blocks of a range have in common.
#[derive(Clone, Copy, Debug)]
struct Common {
    state: State,
    permission: Permission,
    /// How many blocks a change of the range can need.
    num_blocks: usize,
}

impl Table {
    /// Takes over the table that the kernel was started with. `root` is its first
    /// level, and `all` is what it translates.
    #[doc(alias = "InitializeForKernel")]
    pub(crate) fn for_kernel(
        memory: &'static KernelMemory,
        root: PhysicalAddress,
        all: Region,
    ) -> Self {
        let resource = SystemResource::System(memory);
        let mut entries = Entries::new(memory.linear(), None);
        let blocks = BlockManager::new(&resource, all.start, all.end)
            .expect("there is memory for the first block");
        Self {
            memory,
            entries: PageTable::for_kernel(&mut entries, root, all.size()),
            process_space: None,
            regions: Regions::for_kernel(all),
            limit: None,
            placement: Placement::from(Pool::System),
            has_aslr: true,
            fill: FillValues::default(),
            merges_for_devices: false,
            shares_code_with_devices: false,
            physical: LightMutex::new(()),
            devices: LightMutex::new(()),
            state: LightMutex::new(TableState {
                blocks,
                heap_end: ProcessAddress::NULL,
                max_heap_size: 0,
                mapped_physical: 0,
                mapped_unsafe: 0,
                mapped_insecure: 0,
            }),
            resource,
        }
    }

    fn lock(&self) -> LockedTable<'_> {
        LockedTable {
            table: self,
            state: self.state.lock(),
        }
    }

    pub(crate) fn memory(&self) -> &'static KernelMemory {
        self.memory
    }

    fn is_kernel(&self) -> bool {
        self.process_space.is_none()
    }

    #[doc(alias = "GetNumGuardPages")]
    fn num_guard_pages(&self) -> usize {
        if self.is_kernel() {
            NUM_GUARD_PAGES_OF_KERNEL
        } else {
            NUM_GUARD_PAGES_OF_PROCESS
        }
    }

    fn expect_contains(&self, address: ProcessAddress, size: usize) -> Result<(), Error> {
        if self.contains(address, size) {
            Ok(())
        } else {
            Err(svc::INVALID_CURRENT_MEMORY)
        }
    }

    /// Checks that a range can have a state.
    fn expect_can_contain(
        &self,
        address: ProcessAddress,
        size: usize,
        state: State,
    ) -> Result<(), Error> {
        let state: MemoryState = state.user_state();
        if self.regions.can_contain(address, size, state) {
            Ok(())
        } else {
            Err(svc::INVALID_CURRENT_MEMORY)
        }
    }

    fn is_heap(&self, address: PhysicalAddress) -> bool {
        self.memory.manager().contains(address, PAGE_SIZE)
    }

    fn new_group(&self) -> PageGroup {
        PageGroup::new(&self.resource)
    }
}

impl<'a> LockedTable<'a> {
    /// Starts a change of the entries. The result must be dropped before the lock.
    fn updater(&self) -> Updater<'a> {
        let table = self.table;
        Updater::new(&table.entries, &table.resource, table.process_space)
    }

    fn spare_blocks(&self, count: usize) -> Result<SpareBlocks<'a>, Error> {
        SpareBlocks::new(&self.table.resource, count)
    }

    fn runs(&self, address: ProcessAddress, size: usize) -> Runs<'a> {
        let table = self.table;
        let entries = Entries::new(table.memory.linear(), table.process_space);
        Runs::new(&table.entries, entries, address, size)
    }

    #[doc(alias = "GetPhysicalAddressLocked")]
    fn physical_address(&self, address: ProcessAddress) -> Option<PhysicalAddress> {
        let table = self.table;
        let entries = Entries::new(table.memory.linear(), table.process_space);
        table.entries.physical_address(&entries, address)
    }

    /// Returns the blocks of a range that is in the address space.
    fn blocks_in(
        &self,
        address: ProcessAddress,
        size: usize,
    ) -> impl Iterator<Item = MemoryBlock> + use<'_> {
        let last = address + (size - 1);
        let blocks = self.state.blocks.blocks_from(address);
        blocks.take_while(move |block| block.address <= last)
    }

    /// Checks that each block is as expected, although they can be different.
    /// Returns how many blocks a change of the range can need.
    #[doc(alias = "CheckMemoryStateContiguous")]
    fn check_each(
        &self,
        address: ProcessAddress,
        size: usize,
        expected: &Expected,
    ) -> Result<usize, Error> {
        let mut first = None;
        let mut end = ProcessAddress::NULL;
        for block in self.blocks_in(address, size) {
            expected.check(&block)?;
            first.get_or_insert(block.address);
            end = block.end_address();
        }
        let is_split_at_start = first != Some(address.align_down(PAGE_SIZE));
        let is_split_at_end = end != (address + size).align_up(PAGE_SIZE);
        Ok(usize::from(is_split_at_start) + usize::from(is_split_at_end))
    }

    /// Checks that all blocks are as expected and have the same properties.
    #[doc(alias = "CheckMemoryState")]
    fn check(
        &self,
        address: ProcessAddress,
        size: usize,
        expected: &Expected,
    ) -> Result<Common, Error> {
        let ignored = expected.ignored;
        let mut blocks = self.blocks_in(address, size).peekable();
        let first = blocks.peek().copied();
        let first = first.expect("the range is in the address space");
        let mut end = first.end_address();
        for block in blocks {
            if block.state != first.state
                || block.permission != first.permission
                || block.attribute | ignored != first.attribute | ignored
            {
                return Err(svc::INVALID_CURRENT_MEMORY);
            }
            expected.check(&block)?;
            end = block.end_address();
        }
        let is_split_at_start = first.address != address.align_down(PAGE_SIZE);
        let is_split_at_end = end != (address + (size - 1)).align_down(PAGE_SIZE) + PAGE_SIZE;
        Ok(Common {
            state: first.state,
            permission: first.permission,
            num_blocks: usize::from(is_split_at_start) + usize::from(is_split_at_end),
        })
    }

    /// Finds a place for a mapping, with free pages on both sides.
    #[doc(alias = "FindFreeArea")]
    fn find_free_area(&self, region: &Region, area: &FreeArea) -> Option<ProcessAddress> {
        const NUM_TRIES: usize = 8;
        let num_pages = region.size() / PAGE_SIZE;
        let (first, last) = area.starts_in(region.start, num_pages)?;
        let blocks = &self.state.blocks;
        if self.table.has_aslr {
            let max = (last - first) / area.alignment;
            let random = self.table.memory.random();
            let guard = area.guard_pages * PAGE_SIZE;
            for _ in 0..NUM_TRIES {
                let start = first + random.up_to(max) * area.alignment;
                let block = blocks.find(start).expect("the region has blocks");
                let size = area.num_pages * PAGE_SIZE + guard;
                if block.state == State::FREE
                    && block.address + guard <= start
                    && start + (size - 1) <= block.last_address()
                {
                    return Some(start);
                }
            }
            let start = first + random.up_to(max) * area.alignment;
            let num_pages = (region.end - start) / PAGE_SIZE;
            if let Some(start) = blocks.find_free_area(start, num_pages, area) {
                return Some(start);
            }
        }
        blocks.find_free_area(region.start, num_pages, area)
    }

    /// Adds the pages behind a range to an empty group.
    fn make_page_group(
        &self,
        group: &mut PageGroup,
        address: ProcessAddress,
        num_pages: usize,
    ) -> Result<(), Error> {
        if !group.is_empty() {
            return Err(svc::INVALID_CURRENT_MEMORY);
        }
        for run in self.runs(address, num_pages * PAGE_SIZE) {
            let start = run.start.filter(|start| self.table.is_heap(*start));
            let start = start.ok_or(svc::INVALID_CURRENT_MEMORY)?;
            group.add(start, run.size / PAGE_SIZE)?;
        }
        Ok(())
    }

    /// Returns whether a range has exactly the pages of a group.
    #[doc(alias = "IsValidPageGroup")]
    fn has_page_group(&self, group: &PageGroup, address: ProcessAddress, num_pages: usize) -> bool {
        let mut blocks = group.blocks();
        let mut block = None;
        for run in self.runs(address, num_pages * PAGE_SIZE) {
            let Some(start) = run.start.filter(|start| self.table.is_heap(*start)) else {
                return false;
            };
            // Blocks that are next to each other are separate if they were added in
            // another order, but one run can only be a part of one block.
            let Some((first, size)) = block.take().or_else(|| {
                let block = blocks.next()?;
                Some((block.start, block.size()))
            }) else {
                return false;
            };
            if first != start || size < run.size {
                return false;
            }
            block = (size > run.size).then(|| (first + run.size, size - run.size));
        }
        block.is_none()
    }
}
