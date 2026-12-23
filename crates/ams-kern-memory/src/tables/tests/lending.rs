// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Memory that other processes and devices use.

use ams_svc::MemoryAttribute;

use super::*;
use crate::pages::group::OpenPages;

const READ: Permission = Permission::USER_READ;
const READ_WRITE: Permission = Permission::USER_READ_WRITE;
const KERNEL_ONLY: Permission = Permission::KERNEL_READ_WRITE.union(Permission::NOT_MAPPED);

pub fn heap_byte(offset: usize) -> u8 {
    (offset * 31 + offset / 256) as u8 | 1
}

/// Creates a process whose heap has no zeros.
pub fn process_with_heap(memory: &'static KernelMemory, index: usize, size: usize) -> Process {
    let process = Process::with(memory, index, Flags::ENABLE_ASLR, 32 * MIB);
    process.table.set_max_heap_size(size);
    let heap = process.table.set_heap_size(size).unwrap();
    let bytes: Vec<u8> = (0..size).map(heap_byte).collect();
    let locked = process.table.lock();
    locked
        .copy_parts(heap, size, |linear, start, offset, size| {
            linear.write(start, &bytes[offset..offset + size]);
            Ok(())
        })
        .unwrap();
    drop(locked);
    process
}

pub fn heap(process: &Process) -> ProcessAddress {
    process.table.region(MemoryState::NORMAL).start
}

/// Returns what a range has, without a check of who can see it.
pub fn content(table: &Table, address: ProcessAddress, size: usize) -> Vec<u8> {
    let mut bytes = std::vec![0; size];
    let locked = table.lock();
    locked
        .copy_parts(address, size, |linear, start, offset, size| {
            linear.read(start, &mut bytes[offset..offset + size]);
            Ok(())
        })
        .unwrap();
    bytes
}

#[test]
fn receivers_get_copies_of_pages_with_other_data() {
    let _simulation = Simulation::new();
    let memory = testing::memory();
    let sender = process_with_heap(memory, 0, 8 * PAGE_SIZE);
    let receiver = Process::with(memory, 1, Flags::ENABLE_ASLR, 32 * MIB);
    let heap = heap(&sender);
    // The start and the size of the buffer, and the numbers of copied and of lent
    // pages.
    for (start, size, num_copied, num_lent) in [
        (0, PAGE_SIZE, 0, 1),
        (0, 8 * PAGE_SIZE, 0, 8),
        (0, 1, 1, 0),
        (0x123, 0x456, 1, 0),
        (0xFFF, 2, 2, 0),
        (0xFFF, 1, 1, 0),
        (0x800, PAGE_SIZE, 2, 0),
        (0x800, 2 * PAGE_SIZE, 2, 1),
        (0x800, 2 * PAGE_SIZE + 0x800, 1, 2),
        (PAGE_SIZE, 2 * PAGE_SIZE + 1, 1, 2),
    ] {
        for has_content in [true, false] {
            let from = heap + start;
            let address = receiver
                .table
                .borrow_from(&sender.table, from, size, READ, State::IPC, has_content)
                .unwrap();
            assert_eq!(address.offset_in(PAGE_SIZE), start % PAGE_SIZE);
            let info = receiver.table.query(address).unwrap();
            assert_eq!((info.state, info.permission), (State::IPC, READ));
            assert_eq!(info.num_pages(), num_copied + num_lent);
            assert_eq!(used_memory(&receiver.limit), num_copied * PAGE_SIZE);

            let all = content(&receiver.table, info.address, info.size);
            let mut num_same = 0;
            for (page, bytes) in all.chunks(PAGE_SIZE).enumerate() {
                let old = heap.align_down(PAGE_SIZE) + start / PAGE_SIZE * PAGE_SIZE;
                let old = old + page * PAGE_SIZE;
                let new = info.address + page * PAGE_SIZE;
                if sender.table.physical_address(old) == receiver.table.physical_address(new) {
                    num_same += 1;
                    let info = sender.table.query(old).unwrap();
                    assert_eq!(info.ipc_lock_count, 1);
                    assert_eq!(info.permission, READ);
                    continue;
                }
                for (index, byte) in bytes.iter().enumerate() {
                    let offset = old + index - heap;
                    let is_in_buffer = (start..start + size).contains(&offset);
                    let expected = if is_in_buffer && has_content {
                        heap_byte(offset)
                    } else {
                        0
                    };
                    assert_eq!(*byte, expected);
                }
            }
            assert_eq!(num_same, num_lent);

            receiver
                .table
                .unmap_borrowed(address, size, State::IPC)
                .unwrap();
            sender.table.end_lend(from, size, State::IPC).unwrap();
            assert_eq!(used_memory(&receiver.limit), 0);
            assert_eq!(check_entries(&receiver.table), 0);
            let info = sender.table.query(heap).unwrap();
            assert_eq!((info.size, info.permission), (8 * PAGE_SIZE, READ_WRITE));
        }
    }
    Process::end_all([sender, receiver]);
}

#[test]
fn only_some_memory_can_be_lent() {
    let _simulation = Simulation::new();
    let memory = testing::memory();
    let sender = process_with_heap(memory, 0, 8 * PAGE_SIZE);
    let receiver = Process::with(memory, 1, Flags::ENABLE_ASLR, 32 * MIB);
    let heap = heap(&sender);
    let borrow = |address, size, permission, state| {
        receiver
            .table
            .borrow_from(&sender.table, address, size, permission, state, true)
    };
    let space = sender.table.address_space();
    let error = Err(svc::INVALID_CURRENT_MEMORY);
    assert_eq!(borrow(space.end - 1, 2, READ, State::IPC), error);
    // The range is checked before the state.
    assert_eq!(borrow(space.end - 1, 2, READ, State::NORMAL), error);
    assert_eq!(borrow(heap, 0, READ, State::IPC), error);
    let result = borrow(heap, 1, READ, State::NORMAL);
    assert_eq!(result, Err(svc::INVALID_COMBINATION));
    assert_eq!(borrow(heap - 1, 2, READ, State::IPC), error);
    assert_eq!(borrow(heap, 8 * PAGE_SIZE + 1, READ, State::IPC), error);

    // The last page is not writable, so the first ones are given back.
    let last = heap + 7 * PAGE_SIZE;
    let permission = MemoryPermission::READ;
    sender
        .table
        .set_memory_permission(last, PAGE_SIZE, permission)
        .unwrap();
    assert_eq!(borrow(heap, 8 * PAGE_SIZE, READ_WRITE, State::IPC), error);
    check_permissions(&sender.table, &Region::new(heap, 8 * PAGE_SIZE));
    assert_eq!(sender.table.query(heap).unwrap().permission, READ_WRITE);

    // Two receivers can read, but nobody else can use what one can write.
    let first = borrow(heap, PAGE_SIZE, READ_WRITE, State::IPC).unwrap();
    assert_eq!(sender.table.query(heap).unwrap().permission, KERNEL_ONLY);
    assert_eq!(borrow(heap, PAGE_SIZE, READ, State::IPC), error);
    sender.table.end_lend(heap, PAGE_SIZE, State::IPC).unwrap();
    let result = receiver
        .table
        .unmap_borrowed(first, PAGE_SIZE, State::NON_DEVICE_IPC);
    assert_eq!(result, Err(svc::INVALID_CURRENT_MEMORY));
    receiver
        .table
        .unmap_borrowed(first, PAGE_SIZE, State::IPC)
        .unwrap();

    // Devices can only use the memory at the same time for two of the states.
    let device = MemoryPermission::READ;
    let share = |address| {
        sender
            .table
            .share_with_device(address, PAGE_SIZE, device, true, true)
    };
    assert_eq!(share(heap), Ok(false));
    assert_eq!(borrow(heap, 1, READ, State::IPC), error);
    let second = borrow(heap, 1, READ, State::NON_SECURE_IPC).unwrap();
    sender
        .table
        .end_lend(heap, 1, State::NON_SECURE_IPC)
        .unwrap();
    receiver
        .table
        .unmap_borrowed(second, 1, State::NON_SECURE_IPC)
        .unwrap();
    sender.table.unshare_with_device(heap, PAGE_SIZE).unwrap();
    let result = sender.table.unshare_with_device(heap, PAGE_SIZE);
    assert_eq!(result, Err(svc::INVALID_CURRENT_MEMORY));

    assert!(testing::panics(|| {
        let _ = sender.table.end_lend(heap, PAGE_SIZE, State::IPC);
    }));
}

/// What the test knows about a page of the heap.
#[derive(Clone, Copy, Debug)]
struct Lent {
    permission: Permission,
    num_ipc: u16,
    /// What the first receiver has left.
    kept: Permission,
    num_devices: u16,
    locked: Option<Permission>,
}

impl Lent {
    fn permission(&self) -> Permission {
        if self.num_ipc != 0 {
            self.kept
        } else {
            self.locked.unwrap_or(self.permission)
        }
    }

    fn attribute(&self) -> Attribute {
        let mut attribute = Attribute::empty();
        attribute.set(Attribute::LOCKED, self.locked.is_some());
        attribute.set(Attribute::IPC_LOCKED, self.num_ipc != 0);
        attribute.set(Attribute::DEVICE_SHARED, self.num_devices != 0);
        attribute
    }

    fn is_unused(&self) -> bool {
        self.attribute().is_empty()
    }
}

/// Something that ends later.
#[derive(Debug)]
enum Use {
    Ipc {
        receiver: usize,
        address: ProcessAddress,
        start: usize,
        size: usize,
        state: State,
    },
    Device {
        first: usize,
        count: usize,
    },
    Transfer {
        first: usize,
        count: usize,
        pages: OpenPages<PageGroup>,
    },
}

const NUM_PAGES: usize = 48;

fn check_lent(process: &Process, pages: &[Lent]) {
    let start = heap(process);
    for (index, page) in pages.iter().enumerate() {
        let info = process.table.query(start + index * PAGE_SIZE).unwrap();
        assert_eq!(info.state, State::NORMAL);
        assert_eq!(info.permission, page.permission(), "page {index}: {info:?}");
        assert_eq!(info.attribute, page.attribute());
        assert_eq!(info.ipc_lock_count, page.num_ipc);
        assert_eq!(info.device_use_count, page.num_devices);
    }
    check_permissions(&process.table, &Region::new(start, pages.len() * PAGE_SIZE));
}

#[test]
fn random_uses_match_a_simple_model() {
    let _simulation = Simulation::new();
    let memory = testing::memory();
    let heap_size = NUM_PAGES * PAGE_SIZE;
    // One of the receivers is the sender itself.
    let receivers = [
        process_with_heap(memory, 0, heap_size),
        Process::with(memory, 1, Flags::ENABLE_ASLR, 32 * MIB),
        Process::with(memory, 2, Flags::empty(), 32 * MIB),
    ];
    let sender = &receivers[0];
    let table = &sender.table;
    let start = heap(sender);
    let mut random = TinyMt::from_seed(777);
    let mut pages = [Lent {
        permission: READ_WRITE,
        num_ipc: 0,
        kept: READ,
        num_devices: 0,
        locked: None,
    }; NUM_PAGES];
    let mut uses: Vec<Use> = Vec::new();
    let mut num_done = [0; 5];
    let mut num_impossible = 0;
    let mut num_short = 0;
    for step in 0..6000 {
        let shortage = Shortage::random(memory, &mut random);
        let mut below = |end: usize| random.next_u32() as usize % end;
        let first = below(NUM_PAGES);
        let max = [2, 10, NUM_PAGES][below(3)].min(NUM_PAGES - first);
        let count = 1 + below(max);
        let address = start + first * PAGE_SIZE;
        let size = count * PAGE_SIZE;
        let kind = below(12);
        // An operation without memory for its tables changes nothing.
        let mut is_done = |result: Result<(), Error>, is_possible: bool| match result {
            Ok(()) => {
                assert!(is_possible);
                true
            }
            Err(svc::OUT_OF_RESOURCE) => {
                num_short += 1;
                false
            }
            Err(error) => {
                assert_eq!(error, svc::INVALID_CURRENT_MEMORY);
                assert!(!is_possible);
                num_impossible += 1;
                false
            }
        };
        let is_done = match kind {
            0..3 => {
                let offset = below(PAGE_SIZE) * below(2);
                let start_offset = first * PAGE_SIZE + offset;
                let max = (size - offset).min(heap_size - start_offset);
                let size = [max, 1 + below(max)][below(2)];
                let permission = [READ, READ, READ_WRITE][below(3)];
                let states = [State::IPC, State::NON_SECURE_IPC, State::NON_DEVICE_IPC];
                let state = states[below(3)];
                let receiver = below(3);
                let has_content = below(2) == 0;
                let from = start + start_offset;
                let result = receivers[receiver].table.borrow_from(
                    table,
                    from,
                    size,
                    permission,
                    state,
                    has_content,
                );
                let end = start_offset + size;
                let touched = start_offset / PAGE_SIZE..end.div_ceil(PAGE_SIZE);
                let is_possible = pages[touched].iter().all(|page| {
                    page.permission().contains(permission)
                        && page.locked.is_none()
                        && (page.num_devices == 0 || state != State::IPC)
                });
                let is_done = is_done(result.map(|_| ()), is_possible);
                if is_done {
                    let kept = if permission == READ {
                        READ
                    } else {
                        KERNEL_ONLY
                    };
                    let inner = start_offset.div_ceil(PAGE_SIZE)..end / PAGE_SIZE;
                    if !inner.is_empty() {
                        for page in &mut pages[inner] {
                            if page.num_ipc == 0 {
                                page.kept = kept;
                            }
                            page.num_ipc += 1;
                        }
                    }
                    let address = result.unwrap();
                    if has_content {
                        let bytes = content(&receivers[receiver].table, address, size);
                        let expected = (start_offset..end).map(heap_byte);
                        assert!(bytes.into_iter().eq(expected));
                    }
                    uses.push(Use::Ipc {
                        receiver,
                        address,
                        start: start_offset,
                        size,
                        state,
                    });
                }
                is_done
            }
            3 => {
                let permission = [MemoryPermission::READ, MemoryPermission::READ_WRITE][below(2)];
                let result = table.set_memory_permission(address, size, permission);
                let range = &mut pages[first..first + count];
                let is_possible = range
                    .iter()
                    .all(|page| page.is_unused() && page.permission == range[0].permission);
                let is_done = is_done(result, is_possible);
                if is_done {
                    for page in range {
                        page.permission = permission.into();
                    }
                }
                is_done
            }
            4 => {
                let permission = [MemoryPermission::READ, MemoryPermission::READ_WRITE][below(2)];
                let result =
                    table.share_with_device(address, size, permission, below(2) == 0, true);
                let range = &mut pages[first..first + count];
                let is_possible = range.iter().all(|page| {
                    page.permission() == range[0].permission()
                        && page.permission().contains(permission.into())
                        && page.num_ipc == 0
                        && page.locked.is_none()
                });
                let is_done = is_done(result.map(|_| ()), is_possible);
                if is_done {
                    if table.end_device_map(address, size).is_err() {
                        // This is what the caller does when the memory is not enough.
                        drop(shortage);
                        table.unshare_with_device(address, size).unwrap();
                    } else {
                        range.iter_mut().for_each(|page| page.num_devices += 1);
                        uses.push(Use::Device { first, count });
                    }
                }
                is_done
            }
            5 => {
                let permission = [MemoryPermission::empty(), MemoryPermission::READ_WRITE];
                let permission = permission[below(2)];
                let result = table.lock_for_transfer_memory(address, size, permission);
                let range = &mut pages[first..first + count];
                let is_possible = range
                    .iter()
                    .all(|page| page.is_unused() && page.permission == READ_WRITE);
                let (result, group) = match result {
                    Ok(group) => (Ok(()), Some(group)),
                    Err(error) => (Err(error), None),
                };
                let is_done = is_done(result, is_possible);
                if let Some(group) = group {
                    for page in range {
                        page.locked = Some(permission.into());
                    }
                    uses.push(Use::Transfer {
                        first,
                        count,
                        pages: group,
                    });
                }
                is_done
            }
            _ if uses.is_empty() => false,
            _ => {
                let index = below(uses.len());
                let result = match &uses[index] {
                    Use::Ipc {
                        receiver,
                        address,
                        start: offset,
                        size,
                        state,
                    } => {
                        let receiver = &receivers[*receiver].table;
                        let from = start + *offset;
                        table.end_lend(from, *size, *state).inspect(|()| {
                            let mut shortage = Some(shortage);
                            while let Err(error) = receiver.unmap_borrowed(*address, *size, *state)
                            {
                                assert_eq!(error, svc::OUT_OF_RESOURCE);
                                drop(shortage.take().expect("there is enough memory"));
                            }
                            let inner = offset.div_ceil(PAGE_SIZE)..(offset + size) / PAGE_SIZE;
                            if !inner.is_empty() {
                                pages[inner].iter_mut().for_each(|page| page.num_ipc -= 1);
                            }
                        })
                    }
                    Use::Device { first, count } => {
                        let address = start + first * PAGE_SIZE;
                        let size = count * PAGE_SIZE;
                        table.begin_device_unmap(address, size, true).inspect(|()| {
                            table.unshare_with_device(address, size).unwrap();
                            let range = &mut pages[*first..first + count];
                            range.iter_mut().for_each(|page| page.num_devices -= 1);
                        })
                    }
                    Use::Transfer {
                        first,
                        count,
                        pages: group,
                    } => {
                        let address = start + first * PAGE_SIZE;
                        let size = count * PAGE_SIZE;
                        table
                            .unlock_for_transfer_memory(address, size, group.group())
                            .inspect(|()| {
                                let range = &mut pages[*first..first + count];
                                range.iter_mut().for_each(|page| page.locked = None);
                            })
                    }
                };
                let is_done = is_done(result, true);
                if is_done {
                    uses.swap_remove(index);
                }
                is_done
            }
        };
        let kind = [0, 0, 0, 1, 2, 3, 4, 4, 4, 4, 4, 4][kind];
        num_done[kind] += u32::from(is_done);
        if step % 8 == 0 {
            check_lent(sender, &pages);
            check_entries(table);
        }
    }
    assert!(num_done.iter().all(|count| *count > 100), "{num_done:?}");
    assert!(num_impossible > 500 && num_short > 100, "{num_short}");
    for item in uses {
        match item {
            Use::Ipc {
                receiver,
                address,
                start: offset,
                size,
                state,
            } => {
                let receiver = &receivers[receiver].table;
                receiver.unmap_borrowed(address, size, state).unwrap();
                table.end_lend(start + offset, size, state).unwrap();
            }
            Use::Device { first, count } => {
                let address = start + first * PAGE_SIZE;
                let size = count * PAGE_SIZE;
                table.unshare_with_device(address, size).unwrap();
            }
            Use::Transfer {
                first,
                count,
                pages,
            } => {
                let address = start + first * PAGE_SIZE;
                let size = count * PAGE_SIZE;
                table
                    .unlock_for_transfer_memory(address, size, pages.group())
                    .unwrap();
            }
        }
    }
    for (index, page) in pages.iter().enumerate() {
        if page.permission != READ_WRITE {
            let address = start + index * PAGE_SIZE;
            let permission = MemoryPermission::READ_WRITE;
            table
                .set_memory_permission(address, PAGE_SIZE, permission)
                .unwrap();
        }
    }
    let info = table.query(start).unwrap();
    assert_eq!((info.address, info.size), (start, heap_size));
    assert_eq!(info.user_info().attribute, MemoryAttribute::empty());
    let expected = (0..heap_size).map(heap_byte);
    assert!(content(table, start, heap_size).into_iter().eq(expected));
    for receiver in &receivers[1..] {
        assert_eq!(check_entries(&receiver.table), 0);
        assert_eq!(used_memory(&receiver.limit), 0);
    }
    assert_eq!(check_entries(table), heap_size);
    assert_eq!(used_memory(&sender.limit), heap_size);
    Process::end_all(receivers);
}
