// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use std::collections::HashMap;

use super::*;
use crate::page_table::{Access, Attributes, MemoryType, Shareability};

const ROOT: PhysicalAddress = PhysicalAddress::new(0x10_0000);
const DATA: PhysicalAddress = PhysicalAddress::new(0x8000_0000);
const ATTRIBUTES: Attributes = Attributes::new(
    Access::UserReadWrite,
    MemoryType::Normal,
    Shareability::Inner,
    true,
);
const ANY_HEAD: DisableMerge = DisableMerge::HEAD.union(DisableMerge::HEAD_AND_BODY);
const MIB: usize = 1 << 20;

#[derive(Default)]
struct Tables {
    entries: HashMap<PhysicalAddress, Entry>,
    updates: usize,
}

impl TableMemory for Tables {
    fn read(&self, entry: PhysicalAddress) -> Entry {
        self.entries.get(&entry).copied().unwrap_or(Entry::EMPTY)
    }

    fn write(&mut self, entry: PhysicalAddress, value: Entry) {
        self.entries.insert(entry, value);
    }

    fn order_writes(&mut self) {}

    fn note_updated(&mut self) {
        self.updates += 1;
    }
}

fn block(address: PhysicalAddress, level: Level, flags: DisableMerge) -> Entry {
    Entry::block(address, level, ATTRIBUTES, flags, false)
}

/// Returns a table for 4 GiB that maps the 32 MiB at 1 GiB with blocks of 2 MiB.
fn table() -> (Tables, PageTable) {
    let mut memory = Tables::default();
    let l2 = ROOT + PAGE_SIZE;
    memory.write(entry_at(ROOT, 1), Entry::table(l2, false, true, 16));
    for index in 0..16 {
        let flags = match index {
            0 => ANY_HEAD,
            15 => DisableMerge::TAIL,
            _ => DisableMerge::empty(),
        };
        let address = DATA + index * 2 * MIB;
        memory.write(entry_at(l2, index), block(address, Level::L2, flags));
    }
    (memory, PageTable::for_process(ROOT, 4 << 30))
}

#[test]
fn walks_over_all_blocks() {
    let (memory, table) = table();
    let start = ProcessAddress::new(0x4000_0000);
    let (mut cursor, first) = table.find(&memory, start + 0x1234).unwrap();
    assert_eq!(first.address, Some(DATA + 0x1234));
    assert_eq!((first.size, cursor.level), (2 * MIB, Level::L2));
    assert_eq!(table.address_of(&cursor), start);
    for index in 1..16 {
        let next = table.advance(&memory, &mut cursor).unwrap();
        assert_eq!(next.address, Some(DATA + index * 2 * MIB));
        assert_eq!(table.address_of(&cursor), start + index * 2 * MIB);
    }
    for _ in 16..512 {
        let next = table.advance(&memory, &mut cursor).unwrap();
        assert_eq!((next.address, next.size), (None, 2 * MIB));
    }
    for _ in 2..4 {
        let next = table.advance(&memory, &mut cursor).unwrap();
        assert_eq!((next.address, next.size), (None, 1 << 30));
    }
    assert_eq!(table.advance(&memory, &mut cursor), None);
    assert_eq!(table.count_tables(&memory), 2);
}

#[test]
fn addresses_outside_have_no_block() {
    let (mut memory, table) = table();
    let find = |address| table.find(&memory, ProcessAddress::new(address));
    assert!(find(0xFFFF_FFFF).is_some());
    for address in [0x1_0000_0000, 0x80_4000_0000, 0xFFFF_FF80_4000_0000] {
        assert!(find(address).is_none());
    }

    for entry in memory.entries.values_mut() {
        // The boot code does not know the mark of the kernel.
        *entry = Entry::from_raw(entry.to_raw() & !(1 << 58));
    }
    let kernel = PageTable::for_kernel(&mut memory, ROOT, 4 << 30);
    let find = |address| kernel.physical_address(&memory, ProcessAddress::new(address));
    assert_eq!(find(0xFFFF_FFFF_4000_0000), Some(DATA));
    assert_eq!(find(0xFFFF_FFFE_FFFF_FFFF), None);
    assert_eq!(find(0x4000_0000), None);
    let last = ProcessAddress::new(0xFFFF_FFFF_4200_0000 - 1);
    let (cursor, block) = kernel.find(&memory, last).unwrap();
    assert_eq!(block.address, Some(DATA + 32 * MIB - 1));
    assert_eq!(kernel.address_of(&cursor), last.align_down(2 * MIB));
}

#[test]
fn tables_of_the_kernel_are_never_empty() {
    let mut memory = Tables::default();
    let (l2, l3) = (ROOT + PAGE_SIZE, ROOT + 2 * PAGE_SIZE);
    let mapped = |raw: u64| Entry::from_raw(raw);
    memory.write(entry_at(ROOT, 511), mapped(l2.get() | 3));
    memory.write(entry_at(l2, 7), mapped(l3.get() | 3));
    memory.write(entry_at(l2, 8), mapped(0x8020_0000 | 1));
    memory.write(entry_at(l3, 9), mapped(0x8000_9000 | 3));
    PageTable::for_kernel(&mut memory, ROOT, 512 << 30);
    assert_eq!(memory.read(entry_at(ROOT, 511)).table_references(), 3);
    assert_eq!(memory.read(entry_at(l2, 7)).table_references(), 2);
    assert!(memory.read(entry_at(l2, 8)).is_block(Level::L2));
    assert!(memory.read(entry_at(l3, 9)).is_block(Level::L3));
    assert_eq!(memory.read(entry_at(l3, 8)), Entry::EMPTY);
}

#[test]
fn splitting_and_merging_are_inverse() {
    let (mut memory, table) = table();
    let original = memory.entries.clone();
    let start = ProcessAddress::new(0x4000_0000);
    let (mut cursor, _) = table.find(&memory, start).unwrap();

    // First to one contiguous block of 32 MiB.
    assert_eq!(PageTable::merge(&mut memory, &mut cursor), Some(None));
    let (mut cursor, block) = table.find(&memory, start + 5 * MIB).unwrap();
    assert_eq!((block.size, cursor.is_contiguous), (32 * MIB, true));
    assert_eq!(block.address, Some(DATA + 5 * MIB));
    assert_eq!(block.disable_merge, DisableMerge::all());
    let mut end = cursor;
    let after = table.advance(&memory, &mut end).unwrap();
    assert_eq!(after.address, None);
    assert_eq!(table.address_of(&end), start + 32 * MIB);
    // The rest of the table is empty, so this is the largest block.
    assert_eq!(PageTable::merge(&mut memory, &mut cursor), None);

    // Then down to one page.
    let page = start + 5 * MIB;
    let (mut cursor, _) = table.find(&memory, page).unwrap();
    let block = table.separate(&mut memory, &mut cursor, page, None);
    assert_eq!((block.size, block.address), (2 * MIB, Some(DATA + 5 * MIB)));
    assert_eq!(memory.entries, original);
    let new_table = ROOT + 8 * PAGE_SIZE;
    let block = table.separate(&mut memory, &mut cursor, page, Some(new_table));
    assert_eq!((block.size, cursor.level), (0x10000, Level::L3));
    let parent = memory.read(cursor.parent().unwrap());
    assert_eq!(
        (parent.table_address(), parent.table_references()),
        (new_table, 512)
    );
    let block = table.separate(&mut memory, &mut cursor, page, None);
    assert_eq!((block.size, block.address), (0x1000, Some(DATA + 5 * MIB)));

    // And back.
    assert_eq!(PageTable::merge(&mut memory, &mut cursor), Some(None));
    let freed = PageTable::merge(&mut memory, &mut cursor);
    assert_eq!(freed, Some(Some(new_table)));
    assert_eq!((cursor.level, cursor.is_contiguous), (Level::L2, false));
    memory.entries.retain(|address, _| *address < new_table);
    assert_eq!(memory.entries, original);
    assert_eq!(memory.updates, 6);
}

#[test]
fn parts_keep_the_marks_of_the_whole() {
    let (mut memory, table) = table();
    let start = ProcessAddress::new(0x4000_0000);
    for (address, table_index) in [(start, 8), (start + 30 * MIB, 9)] {
        let (mut cursor, _) = table.find(&memory, address).unwrap();
        let new_table = ROOT + table_index * PAGE_SIZE;
        table.separate(&mut memory, &mut cursor, address, Some(new_table));
    }
    let flags = |table_index: usize, index| {
        let entry = entry_at(ROOT + table_index * PAGE_SIZE, index);
        memory.read(entry).disable_merge()
    };
    assert_eq!(flags(8, 0), ANY_HEAD);
    assert_eq!(flags(8, 15), DisableMerge::HEAD_AND_BODY);
    assert_eq!(flags(8, 16), DisableMerge::empty());
    assert_eq!(flags(8, 511), DisableMerge::empty());
    assert_eq!(flags(9, 0), DisableMerge::empty());
    assert_eq!(flags(9, 511), DisableMerge::TAIL);
}

#[test]
fn different_neighbors_do_not_merge() {
    let start = ProcessAddress::new(0x4000_0000);
    let l2 = ROOT + PAGE_SIZE;
    let address = DATA + 6 * MIB;
    let changes = [
        block(address + 2 * MIB, Level::L2, DisableMerge::empty()),
        block(address, Level::L2, DisableMerge::HEAD),
        block(address, Level::L2, DisableMerge::TAIL),
        Entry::block(
            address,
            Level::L2,
            ATTRIBUTES.with_read_only(true),
            DisableMerge::empty(),
            false,
        ),
        Entry::table(address, false, true, 1),
        Entry::EMPTY,
    ];
    for change in changes {
        let (mut memory, table) = table();
        memory.write(entry_at(l2, 3), change);
        let (mut cursor, _) = table.find(&memory, start).unwrap();
        let before = cursor;
        assert_eq!(
            PageTable::merge(&mut memory, &mut cursor),
            None,
            "{change:?}"
        );
        assert_eq!((cursor, memory.updates), (before, 0));
    }
}
