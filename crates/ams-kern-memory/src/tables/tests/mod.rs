// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

mod aliases;
mod copies;
mod device_spaces;
mod devices;
mod lending;
mod physical;
mod shared;

use std::iter;
use std::vec::Vec;

use ams_kern_base::simulation::Simulation;
use ams_kern_core::memory::Info;
use ams_kern_core::page_table::{Attributes, BLOCKS_PER_TABLE, Entry, Level, TableMemory};
use ams_svc::{CreateProcessParameterFlag as Flags, MemoryPermission};
use ams_util::{GIB, MIB, TinyMt};

use super::update::{Merging, Properties};
use super::*;
use crate::testing::{self, limit, used_memory};

const CODE: ProcessAddress = ProcessAddress::new(0x0800_0000);
const CODE_SIZE: usize = 2 * MIB;

struct Process {
    memory: &'static KernelMemory,
    table: ProcessPageTable,
    limit: KRef<ResourceLimit>,
}

impl Process {
    fn new() -> Self {
        Self::with(testing::memory(), 0, Flags::ENABLE_ASLR, 32 * MIB)
    }

    fn with(
        memory: &'static KernelMemory,
        process_index: usize,
        flags: Flags,
        max_size: usize,
    ) -> Self {
        let mut table = ProcessPageTable::EMPTY;
        let limit = limit(max_size);
        table
            .initialize(&ProcessParameters {
                flags: flags | Flags::IS_64_BIT | Flags::ADDRESS_SPACE_64_BIT_39,
                placement: Pool::Application.into(),
                code: Region::new(CODE, CODE_SIZE),
                resource: SystemResource::System(memory),
                limit: limit.clone(),
                process_index,
            })
            .unwrap();
        Self {
            memory,
            table,
            limit,
        }
    }

    /// Ends the only process, and checks that nothing of it is left.
    fn end(self) {
        Self::end_all([self]);
    }

    fn end_all<const N: usize>(mut processes: [Self; N]) {
        for process in &mut processes {
            check_entries(&process.table);
            process.table.finalize();
        }
        let memory = processes[0].memory;
        let resources = memory.resources();
        // The page table of the kernel has the only block.
        assert_eq!(resources.system_blocks.used(), 1);
        assert_eq!(resources.block_infos.used(), 0);
        assert_eq!(resources.tables.slab().used(), 0);
        let manager = memory.manager();
        assert_eq!(manager.free_size(), manager.size());
    }
}

/// Checks the reference counts of all tables and that contiguous blocks are
/// complete. Returns the number of mapped bytes.
fn check_entries(table: &Table) -> usize {
    fn check(entries: &Entries, table: PhysicalAddress, count: usize, level: Level) -> usize {
        let at = |index: usize| entries.read(table + index * size_of::<Entry>());
        let mut size = 0;
        for index in 0..count {
            let entry = at(index);
            if entry.is_block(level) {
                size += level.block_size();
                if entry.is_contiguous() {
                    let first = at(index / 16 * 16);
                    let start = first.block_address(level);
                    assert!(start.is_aligned(level.contiguous_block_size()));
                    let expected = start + index % 16 * level.block_size();
                    assert_eq!(entry.block_address(level), expected);
                    assert_eq!(entry.attributes(), first.attributes());
                }
            } else if let Some(child) = level.child()
                && entry.is_mapped_table()
            {
                let table = entry.table_address();
                let used = (0..BLOCKS_PER_TABLE)
                    .filter(|index| {
                        entries.read(table + index * size_of::<Entry>()) != Entry::EMPTY
                    })
                    .count();
                assert_eq!(entry.table_references(), used);
                assert_ne!(used, 0);
                size += check(entries, table, BLOCKS_PER_TABLE, child);
            } else {
                assert_eq!(entry, Entry::EMPTY);
            }
        }
        size
    }
    assert!(table.lock().state.blocks.is_consistent());
    let entries = Entries::new(table.memory.linear(), table.process_space);
    let count = table.entries.num_l1_entries();
    check(&entries, table.entries.root(), count, Level::L1)
}

/// Checks that all pages in a range are mapped as their blocks say.
fn check_permissions(table: &Table, region: &Region) {
    let locked = table.lock();
    let entries = Entries::new(table.memory.linear(), table.process_space);
    for block in locked.blocks_in(region.start, region.size()) {
        let start = block.address.max(region.start);
        let end = block.end_address().min(region.end);
        for offset in (0..end - start).step_by(PAGE_SIZE) {
            let (cursor, page) = table.entries.find(&entries, start + offset).unwrap();
            assert_eq!(page.address.is_some(), block.state != State::FREE);
            if page.address.is_some() {
                let is_uncached = block.attribute.contains(Attribute::UNCACHED);
                let expected =
                    Properties::new(block.permission, Merging::empty()).uncached(is_uncached);
                let entry = entries.read(cursor.entry());
                assert_eq!(entry.attributes(), expected.attributes(false), "{block:?}");
            }
        }
    }
}

/// Memory for page tables that nobody else can use for a time.
struct Shortage {
    resource: SystemResource,
    blocks: Vec<PhysicalAddress>,
    block_infos: Vec<PhysicalAddress>,
    tables: Vec<PhysicalAddress>,
}

impl Shortage {
    fn none(memory: &'static KernelMemory) -> Self {
        Self {
            resource: SystemResource::System(memory),
            blocks: Vec::new(),
            block_infos: Vec::new(),
            tables: Vec::new(),
        }
    }

    /// Leaves only `count` blocks.
    fn of_blocks(mut self, count: usize) -> Self {
        self.blocks = iter::from_fn(|| self.resource.allocate_block()).collect();
        for block in self.blocks.drain(..count) {
            self.resource.free_block(block);
        }
        self
    }

    fn of_block_infos(mut self, count: usize) -> Self {
        self.block_infos = iter::from_fn(|| self.resource.allocate_block_info()).collect();
        for info in self.block_infos.drain(..count) {
            self.resource.free_block_info(info);
        }
        self
    }

    fn of_tables(mut self, count: usize) -> Self {
        self.tables = iter::from_fn(|| self.resource.allocate_table()).collect();
        for table in self.tables.drain(..count) {
            self.resource.free_table(table);
        }
        self
    }

    /// Leaves only a few objects of a random kind, but only sometimes.
    fn random(memory: &'static KernelMemory, random: &mut TinyMt) -> Self {
        let count = random.next_u32() as usize % 3;
        let shortage = Self::none(memory);
        match random.next_u32() % 12 {
            0 => shortage.of_blocks(count),
            1 => shortage.of_block_infos(count),
            2 => shortage.of_tables(count),
            _ => shortage,
        }
    }
}

impl Drop for Shortage {
    fn drop(&mut self) {
        for block in &self.blocks {
            self.resource.free_block(*block);
        }
        for info in &self.block_infos {
            self.resource.free_block_info(*info);
        }
        for table in &self.tables {
            self.resource.free_table(*table);
        }
    }
}

/// Everything that an operation can change.
#[derive(Debug, PartialEq)]
struct Snapshot {
    blocks: Vec<Info>,
    pages: Vec<(ProcessAddress, PhysicalAddress, Attributes)>,
    used_memory: usize,
    free_memory: usize,
}

impl Snapshot {
    fn new(process: &Process) -> Self {
        let table = &process.table;
        check_entries(table);
        let locked = table.lock();
        let entries = Entries::new(table.memory.linear(), table.process_space);
        let blocks: Vec<_> = locked
            .state
            .blocks
            .blocks_from(CODE - CODE.get() as usize)
            .collect();
        let used = blocks.iter().filter(|block| block.state != State::FREE);
        let pages = used.flat_map(|block| {
            (0..block.size).step_by(PAGE_SIZE).filter_map(|offset| {
                let address = block.address + offset;
                let (cursor, page) = table.entries.find(&entries, address).unwrap();
                let attributes = entries.read(cursor.entry()).attributes();
                Some((address, page.address?, attributes))
            })
        });
        Self {
            pages: pages.collect(),
            blocks: blocks.iter().map(MemoryBlock::info).collect(),
            used_memory: used_memory(&process.limit),
            free_memory: process.memory.manager().free_size(),
        }
    }
}

/// Runs an operation with too little memory of each kind until it succeeds, and
/// checks that nothing of the attempts stays. `undo` reverses the operation.
fn check_shortages(
    process: &Process,
    mut run: impl FnMut() -> Result<(), Error>,
    mut undo: impl FnMut(),
) {
    let mut num_failed = 0;
    for shorten in [
        Shortage::of_blocks,
        Shortage::of_block_infos,
        Shortage::of_tables,
    ] {
        let before = Snapshot::new(process);
        for count in 0.. {
            let shortage = shorten(Shortage::none(process.memory), count);
            let result = run();
            drop(shortage);
            if result.is_ok() {
                undo();
                break;
            }
            assert_eq!(result, Err(svc::OUT_OF_RESOURCE));
            assert_eq!(Snapshot::new(process), before);
            num_failed += 1;
        }
    }
    assert_ne!(num_failed, 0);
}

#[test]
fn stacks_have_guard_pages() {
    let _simulation = Simulation::new();
    let memory = testing::memory();
    let table = memory.page_table();
    let stacks: Vec<_> = (0..8).map(|_| KernelStack::new(memory).unwrap()).collect();
    let error = KernelStack::new(memory).unwrap_err();
    assert_eq!(error, svc::OUT_OF_RESOURCE);
    for stack in &stacks {
        let end = ProcessAddress::new(stack.end().get());
        assert!(testing::STACK_REGION.contains(end - PAGE_SIZE, PAGE_SIZE));
        assert!(table.physical_address(end - 8).is_some());
        assert!(table.physical_address(end).is_none());
        assert!(table.physical_address(end - PAGE_SIZE - 8).is_none());
    }
    drop(stacks);
    assert_eq!(memory.resources().page_buffers.used(), 0);
    assert_eq!(check_entries(table), 0);
}

#[test]
fn threads_share_pages_for_their_regions() {
    let _simulation = Simulation::new();
    let process = Process::new();
    let table = &process.table;
    let pages = ThreadLocalPages::new();
    let regions: Vec<_> = (0..9).map(|_| pages.create(table).unwrap()).collect();
    let first = regions[0].0;
    assert!(first.is_aligned(PAGE_SIZE));
    for (index, (address, _)) in regions[..8].iter().enumerate() {
        assert_eq!(*address, first + index * 0x200);
        let info = table.query(*address).unwrap();
        assert_eq!(info.state, State::THREAD_LOCAL);
        assert_eq!(info.permission, Permission::USER_READ_WRITE);
    }
    let last = regions[8].0;
    assert_ne!(last.align_down(PAGE_SIZE), first);

    pages.delete(table, first + 0x400).unwrap();
    // The lowest page is used first.
    pages.delete(table, last).unwrap();
    assert_eq!(pages.create(table).unwrap().0, first + 0x400);
    assert_eq!(table.query(last).unwrap().state, State::FREE);
    assert_eq!(pages.delete(table, last), Err(svc::INVALID_ADDRESS));
    for (address, _) in &regions[..8] {
        pages.delete(table, *address).unwrap();
    }
    assert_eq!(process.memory.resources().page_buffers.used(), 0);
    assert_eq!(process.memory.resources().thread_local_pages.used(), 0);
    process.end();
}

#[test]
fn the_heap_grows_and_shrinks() {
    let _simulation = Simulation::new();
    let process = Process::new();
    let table = &process.table;
    let heap = table.region(MemoryState::NORMAL);
    assert_eq!(table.set_heap_size(2 * MIB), Err(svc::OUT_OF_MEMORY));
    table.set_max_heap_size(64 * MIB);
    for size in [2 * MIB, 6 * MIB, 6 * MIB, 32 * MIB, 4 * MIB, 0, 8 * MIB] {
        assert_eq!(table.set_heap_size(size), Ok(heap.start));
        assert_eq!(used_memory(&process.limit), size);
        assert_eq!(table.normal_memory_size(), size);
        assert_eq!(check_entries(table), size);
        let info = table.query(heap.start).unwrap();
        assert_eq!(info.state == State::NORMAL, size != 0);
        if size != 0 {
            assert_eq!((info.address, info.size), (heap.start, size));
        }
    }
    assert_eq!(table.set_heap_size(34 * MIB), Err(svc::LIMIT_REACHED));
    assert_eq!(table.set_heap_size(66 * MIB), Err(svc::OUT_OF_MEMORY));
    assert_eq!(check_entries(table), 8 * MIB);

    // A lock on the end of the heap keeps it.
    let end = heap.start + 8 * MIB;
    let read = MemoryPermission::READ;
    table
        .set_memory_permission(end - PAGE_SIZE, PAGE_SIZE, read)
        .unwrap();
    assert_eq!(
        table.set_heap_size(6 * MIB),
        Err(svc::INVALID_CURRENT_MEMORY)
    );
    assert_eq!(table.query(end - 1).unwrap().size, PAGE_SIZE);
    process.end();
}

#[test]
fn code_becomes_data_when_it_is_writable() {
    let _simulation = Simulation::new();
    let process = Process::new();
    let table = &process.table;
    let num_pages = CODE_SIZE / PAGE_SIZE;
    let unmapped = Permission::KERNEL_READ | Permission::NOT_MAPPED;
    table
        .map_new_at(CODE, num_pages, State::CODE, unmapped)
        .unwrap();
    let set = |offset: usize, size, permission| {
        table.set_process_memory_permission(CODE + offset, size, permission)
    };
    set(0, MIB, MemoryPermission::READ | MemoryPermission::EXECUTE).unwrap();
    set(MIB, MIB / 2, MemoryPermission::READ).unwrap();
    let data = MemoryPermission::READ | MemoryPermission::WRITE;
    set(MIB + MIB / 2, MIB / 2, data).unwrap();
    let state = |offset| table.query(CODE + offset).unwrap();
    assert_eq!(state(0).state, State::CODE);
    assert_eq!(state(0).permission, Permission::USER_READ_EXECUTE);
    assert_eq!(state(2 * MIB - 1).state, State::CODE_DATA);
    assert_eq!(table.size_of_state(State::CODE), MIB + MIB / 2);
    // Data cannot become code again.
    let result = set(MIB + MIB / 2, PAGE_SIZE, MemoryPermission::READ);
    assert_eq!(result, Err(svc::INVALID_CURRENT_MEMORY));
    // Both kinds of blocks are in the range.
    let result = set(0, 2 * MIB, MemoryPermission::READ);
    assert_eq!(result, Err(svc::INVALID_CURRENT_MEMORY));
    assert_eq!(check_entries(table), CODE_SIZE);
    process.end();
}

#[test]
fn regions_do_not_overlap() {
    let _simulation = Simulation::new();
    let memory = testing::memory();
    let sizes = RegionSizes::for_memory_size(3 * GIB);
    assert_eq!(sizes.heap_39, 8 * GIB);
    for space in 0..5 {
        for others in [
            Flags::empty(),
            Flags::ENABLE_ASLR,
            Flags::ENABLE_ASLR | Flags::ENABLE_SHADOW_STACK,
            Flags::ENABLE_ASLR | Flags::ENABLE_ADDRESS_SANITIZER,
        ] {
            let flags = Flags::from_bits_retain(space << 1) | others;
            let info = AddressSpace::new(flags, &sizes);
            let code = Region::new(CODE, 16 * MIB);
            for _ in 0..20 {
                let regions = Regions::for_process(flags, &info, code, memory.random());
                let has_shadow_stack = flags.contains(Flags::ENABLE_SHADOW_STACK);
                // The other regions of 32 bits leave no space for it.
                if has_shadow_stack && info.width() == 32 {
                    assert_eq!(regions.unwrap_err(), svc::OUT_OF_MEMORY);
                    continue;
                }
                let regions = regions.unwrap();
                assert_eq!(
                    regions.of(MemoryState::NORMAL).size(),
                    info.size(RegionKind::Heap)
                );
                let heap = regions.of(MemoryState::NORMAL).start;
                assert!(regions.can_contain(heap, PAGE_SIZE, MemoryState::NORMAL));
                assert!(!regions.can_contain(heap, PAGE_SIZE, MemoryState::SHARED));
                assert!(!regions.can_contain(heap, PAGE_SIZE, MemoryState::IPC));
            }
        }
    }
}

/// What a page of the model has.
type Page = (PhysicalAddress, State, Permission);

/// Compares the table with a list of all pages in a range.
fn compare(table: &Table, start: ProcessAddress, pages: &[Option<Page>]) {
    let locked = table.lock();
    let size = pages.len() * PAGE_SIZE;
    let mut address = start;
    for run in locked.runs(start, size) {
        for offset in (0..run.size).step_by(PAGE_SIZE) {
            let page = pages[(address - start) / PAGE_SIZE];
            assert_eq!(
                run.start.map(|start| start + offset),
                page.map(|page| page.0)
            );
            address += PAGE_SIZE;
        }
    }
    for block in locked.blocks_in(start, size) {
        let first = block.address.max(start);
        let end = block.end_address().min(start + size);
        for page in &pages[(first - start) / PAGE_SIZE..(end - start) / PAGE_SIZE] {
            let (state, permission) =
                page.map_or((State::FREE, Permission::empty()), |page| (page.1, page.2));
            assert_eq!((block.state, block.permission), (state, permission));
        }
    }
}

#[test]
fn random_operations_match_a_simple_model() {
    const NUM_PAGES: usize = 3 * MIB / PAGE_SIZE;
    let _simulation = Simulation::new();
    let process = Process::with(testing::memory(), 1, Flags::empty(), 32 * MIB);
    let table = &process.table;
    let mut random = TinyMt::from_seed(4242);
    // Not aligned, so there are partly used tables on both sides.
    let start = CODE + 5 * MIB + 3 * PAGE_SIZE;
    let mut pages = std::vec![None::<Page>; NUM_PAGES];
    let states = [State::SHARED, State::ALIAS_CODE_DATA];
    let mut num_done = [0; 6];
    for step in 0..4000 {
        let mut below = |end: usize| random.next_u32() as usize % end;
        let first = below(NUM_PAGES);
        let max = [2, 20, NUM_PAGES][below(3)].min(NUM_PAGES - first);
        let count = 1 + below(max);
        let address = start + first * PAGE_SIZE;
        let state = states[below(2)];
        let range = &mut pages[first..first + count];
        let operation = below(6);
        let mut is_done = false;
        match operation {
            0 | 1 => {
                let permission = Permission::USER_READ_WRITE;
                let result = table.map_new_at(address, count, state, permission);
                let is_free = range.iter().all(Option::is_none);
                assert_eq!(result.is_ok(), is_free);
                is_done = is_free;
                if is_free {
                    for (index, page) in range.iter_mut().enumerate() {
                        let physical = table.physical_address(address + index * PAGE_SIZE);
                        *page = Some((physical.unwrap(), state, permission));
                    }
                }
            }
            2 => {
                // Maps the same pages at another place too.
                let from = below(NUM_PAGES - count + 1);
                let source = start + from * PAGE_SIZE;
                let group = table.open_group(source, count, &Expected::ANY);
                let old = pages[from..from + count].to_vec();
                let is_same = old.iter().all(|page| {
                    page.is_some_and(|page| {
                        old[0].is_some_and(|first| page.1 == first.1 && page.2 == first.2)
                    })
                });
                assert_eq!(group.is_ok(), is_same);
                if let Ok(group) = group {
                    let permission = Permission::USER_READ;
                    let result = table.map_group(address, group.group(), state, permission);
                    let range = &mut pages[first..first + count];
                    let is_free = range.iter().all(Option::is_none);
                    assert_eq!(result.is_ok(), is_free);
                    is_done = is_free;
                    if is_free {
                        for (page, old) in range.iter_mut().zip(old) {
                            *page = Some((old.unwrap().0, state, permission));
                        }
                    }
                }
            }
            3 => {
                let result = table.unmap(address, count, state);
                let is_possible = range.iter().all(|page| {
                    page.is_some_and(|page| {
                        page.1 == state && Some(page.2) == range[0].map(|first| first.2)
                    })
                });
                assert_eq!(result.is_ok(), is_possible);
                is_done = is_possible;
                if is_possible {
                    range.fill(None);
                }
            }
            _ => {
                let permission = [MemoryPermission::empty(), MemoryPermission::READ][below(2)];
                let result = table.set_memory_permission(address, count * PAGE_SIZE, permission);
                let is_possible = range.iter().all(|page| {
                    page.is_some_and(|page| {
                        page.1 == State::ALIAS_CODE_DATA
                            && Some(page.2) == range[0].map(|first| first.2)
                    })
                });
                assert_eq!(result.is_ok(), is_possible);
                is_done = is_possible;
                if is_possible {
                    for page in range.iter_mut().flatten() {
                        page.2 = permission.into();
                    }
                }
            }
        }
        num_done[operation] += u32::from(is_done);
        if step % 16 == 0 {
            compare(table, start, &pages);
            let mapped = pages.iter().flatten().count();
            assert_eq!(check_entries(table), mapped * PAGE_SIZE);
        }
        if step % 400 == 399 {
            // Starts again, as most operations fail when much is mapped.
            for (index, page) in pages.iter_mut().enumerate() {
                if let Some(page) = page.take() {
                    table.unmap(start + index * PAGE_SIZE, 1, page.1).unwrap();
                }
            }
            assert_eq!(check_entries(table), 0);
        }
    }
    assert!(num_done.iter().all(|count| *count > 20), "{num_done:?}");
    process.end();
}
