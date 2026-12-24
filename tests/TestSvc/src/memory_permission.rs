// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::cell::UnsafeCell;

use ams_results::svc;
use ams_svc::memory_map::arm64::MAP_39_END;
use ams_svc::{HEAP_SIZE_ALIGNMENT, MemoryAttribute, MemoryPermission, MemoryState};
use ams_svc_user::query_memory;
use ams_test_harness::{case, check};

use crate::util::{PAGE_SIZE, ScopedHeap, set_memory_permission, test_memory_range};

const NONE: MemoryPermission = MemoryPermission::empty();
const READ: MemoryPermission = MemoryPermission::READ;
const READ_WRITE: MemoryPermission = MemoryPermission::READ_WRITE;
const UNCACHED: MemoryAttribute = MemoryAttribute::UNCACHED;

const BUFFER_SIZE: usize = 2 * PAGE_SIZE;

/// Two pages of `.bss` that the cases change the access of.
#[repr(C, align(0x1000))]
struct Pages(UnsafeCell<[u8; BUFFER_SIZE]>);

// SAFETY: nothing reads or writes the bytes.
#[allow(unsafe_code)]
unsafe impl Sync for Pages {}

static BUFFER: Pages = Pages(UnsafeCell::new([0; BUFFER_SIZE]));

fn buffer() -> usize {
    BUFFER.0.get().addr()
}

#[allow(unsafe_code)]
fn set_uncached(value: MemoryAttribute) -> ams_results::Result {
    // SAFETY: nothing uses the buffer, so no atomics end up in uncached memory.
    unsafe {
        ams_svc_user::set_memory_attribute(BUFFER.0.get().cast(), BUFFER_SIZE, UNCACHED, value)
    }
}

fn test_buffer(attribute: MemoryAttribute) {
    test_memory_range(
        buffer(),
        BUFFER_SIZE,
        MemoryState::CODE_DATA,
        READ_WRITE,
        attribute,
    );
}

fn test_heap(heap: &ScopedHeap) {
    test_memory_range(
        heap.address(),
        heap.size(),
        MemoryState::NORMAL,
        READ_WRITE,
        MemoryAttribute::empty(),
    );
}

fn invalid_arguments() {
    let buffer = buffer();

    for i in 1..PAGE_SIZE {
        check!(set_memory_permission(buffer + i, PAGE_SIZE, READ) == Err(svc::INVALID_ADDRESS));
        check!(set_memory_permission(buffer, PAGE_SIZE + i, READ) == Err(svc::INVALID_SIZE));
    }

    check!(set_memory_permission(buffer, 0, READ) == Err(svc::INVALID_SIZE));

    let end = usize::MAX & !(PAGE_SIZE - 1);
    check!(set_memory_permission(end, 2 * PAGE_SIZE, READ) == Err(svc::INVALID_CURRENT_MEMORY));
    check!(
        set_memory_permission(MAP_39_END as usize, PAGE_SIZE, READ)
            == Err(svc::INVALID_CURRENT_MEMORY)
    );

    let refused = |permission| {
        set_memory_permission(buffer, PAGE_SIZE, permission)
            == Err(svc::INVALID_NEW_MEMORY_PERMISSION)
    };
    for bits in 0..0x100 {
        let permission = MemoryPermission::from_bits_retain(bits);
        if permission != NONE && permission != READ && permission != READ_WRITE {
            check!(refused(permission));
        }
    }
    check!(refused(MemoryPermission::READ_EXECUTE));
    check!(refused(MemoryPermission::WRITE));
    check!(refused(MemoryPermission::DONT_CARE));
}

fn specific_states() {
    test_buffer(MemoryAttribute::empty());

    let heap = ScopedHeap::new(2 * HEAP_SIZE_ALIGNMENT);
    test_heap(&heap);

    let mut address = 0;
    loop {
        let result = query_memory(address);
        check!(result.is_ok());
        let Ok((info, _)) = result else {
            break;
        };
        let (base, size) = (info.base_address as usize, info.size as usize);

        let can_set = [
            MemoryState::CODE_DATA,
            MemoryState::ALIAS_CODE_DATA,
            MemoryState::NORMAL,
        ]
        .contains(&info.state);
        if can_set && info.attribute.is_empty() {
            check!(set_memory_permission(base, size, READ_WRITE).is_ok());
            test_memory_range(base, size, info.state, READ_WRITE, info.attribute);
            check!(set_memory_permission(base, size, info.permission).is_ok());
        } else {
            check!(set_memory_permission(base, size, READ) == Err(svc::INVALID_CURRENT_MEMORY));
        }

        let next = base.wrapping_add(size);
        if next <= address {
            break;
        }
        address = next;
    }
}

fn move_between_permissions(address: usize, size: usize) {
    let result = query_memory(address);
    check!(result.is_ok());
    let old = result.map(|(info, _)| info.permission).unwrap_or_default();

    let set = |permission| set_memory_permission(address, size, permission).is_ok();
    for source in [NONE, READ, READ_WRITE] {
        for destination in [NONE, READ, READ_WRITE] {
            check!(set(NONE));
            check!(set(source));
            check!(set(destination));
            check!(set(NONE));
        }
    }

    check!(set(old));
}

fn free_movement() {
    move_between_permissions(buffer(), BUFFER_SIZE);

    let heap = ScopedHeap::new(HEAP_SIZE_ALIGNMENT);
    test_heap(&heap);
    move_between_permissions(heap.address(), heap.size());
}

fn non_zero_attribute() {
    test_buffer(MemoryAttribute::empty());

    let set = |permission| set_memory_permission(buffer(), BUFFER_SIZE, permission);
    check!(set(NONE).is_ok());
    check!(set(READ).is_ok());
    check!(set(READ_WRITE).is_ok());

    check!(set_uncached(UNCACHED).is_ok());
    test_buffer(UNCACHED);

    check!(set(NONE) == Err(svc::INVALID_CURRENT_MEMORY));
    check!(set(READ) == Err(svc::INVALID_CURRENT_MEMORY));
    check!(set(READ_WRITE) == Err(svc::INVALID_CURRENT_MEMORY));

    check!(set_uncached(MemoryAttribute::empty()).is_ok());
    test_buffer(MemoryAttribute::empty());

    check!(set(NONE).is_ok());
    check!(set(READ).is_ok());
    check!(set(READ_WRITE).is_ok());
}

pub fn run() {
    case(
        "svc::SetMemoryPermission invalid arguments",
        invalid_arguments,
    );
    case(
        "svc::SetMemoryPermission works on specific states",
        specific_states,
    );
    case(
        "svc::SetMemoryPermission allows for free movement between RW-, R--, ---",
        free_movement,
    );
    case(
        "svc::SetMemoryPermission fails when the memory has non-zero attribute",
        non_zero_attribute,
    );
}
