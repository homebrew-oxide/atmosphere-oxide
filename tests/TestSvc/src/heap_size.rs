// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_results::svc;
use ams_svc::memory_map::arm64::MEMORY_REGION_HEAP_39_SIZE;
use ams_svc::{
    HEAP_SIZE_ALIGNMENT, Handle, InfoType, LimitableResource, MemoryAttribute, MemoryPermission,
    MemoryState,
};
use ams_svc_user::{
    OwnedHandle, info, query_memory, resource_limit_current_value, resource_limit_limit_value,
};
use ams_test_harness::{case, check};
use ams_util::GIB;

use crate::util::{PAGE_SIZE, set_heap_size, set_memory_permission, test_memory_range};

/// Returns the limit of the physical memory of the process, and how much of it is free.
#[allow(unsafe_code)]
fn physical_memory() -> (usize, usize) {
    let limit = ams_os::expect_success(info(InfoType::RESOURCE_LIMIT, Handle::INVALID, 0));
    // SAFETY: the kernel has just made this handle for us.
    let limit = unsafe { OwnedHandle::from_raw(Handle(limit as u32)) };
    let resource = LimitableResource::PHYSICAL_MEMORY_MAX;
    let total = ams_os::expect_success(resource_limit_limit_value(limit.raw(), resource));
    let current = ams_os::expect_success(resource_limit_current_value(limit.raw(), resource));
    (total as usize, (total - current) as usize)
}

/// Returns bytes of the kernel heap.
///
/// # Safety
///
/// The range must be in the heap, and the slice must not live across a change of its size.
#[allow(unsafe_code)]
unsafe fn heap<'a>(address: usize, size: usize) -> &'a mut [u8] {
    // SAFETY: the caller promises that the range is mapped and not used otherwise.
    unsafe {
        core::slice::from_raw_parts_mut(core::ptr::with_exposed_provenance_mut(address), size)
    }
}

fn is_all_one_value(bytes: &[u8]) -> bool {
    bytes.iter().all(|&byte| byte == bytes[0])
}

/// Runs a subcase with the setup and the checks of the case around it.
fn subcase(name: &'static str, body: impl FnOnce()) {
    case(name, || {
        check!(set_heap_size(0).is_ok());

        let initial_memory = physical_memory().1;
        body();
        check!(initial_memory == physical_memory().1);
    });
}

fn test_heap(address: usize, permission: MemoryPermission) {
    test_memory_range(
        address,
        HEAP_SIZE_ALIGNMENT,
        MemoryState::NORMAL,
        permission,
        MemoryAttribute::empty(),
    );
}

#[allow(unsafe_code)]
pub fn run() {
    const SIZE: usize = HEAP_SIZE_ALIGNMENT;

    subcase("svc::SetHeapSize: Unaligned and too big sizes fail", || {
        let mut size = 1;
        while size < SIZE {
            check!(set_heap_size(size) == Err(svc::INVALID_SIZE));
            size = (size + 1).next_multiple_of(PAGE_SIZE);
        }
        check!(set_heap_size(64 * GIB) == Err(svc::INVALID_SIZE));
    });

    subcase(
        "svc::SetHeapSize: Larger size than address space fails",
        || {
            // This fails with the kernel of upstream too: the size is above the largest memory of a
            // console, so SetHeapSize refuses it as INVALID_SIZE before it looks at the region.
            let size = (MEMORY_REGION_HEAP_39_SIZE as usize + 1).next_multiple_of(SIZE);
            check!(set_heap_size(size) == Err(svc::OUT_OF_MEMORY));
        },
    );

    subcase("svc::SetHeapSize: Bounded by resource limit", || {
        let size = (physical_memory().0 + 1).next_multiple_of(SIZE);
        check!(set_heap_size(size) == Err(svc::LIMIT_REACHED));
        let size = (physical_memory().1 + 1).next_multiple_of(SIZE);
        check!(set_heap_size(size) == Err(svc::LIMIT_REACHED));
    });

    subcase("svc::SetHeapSize: SetHeapSize gives heap memory", || {
        let result = set_heap_size(SIZE);
        check!(result.is_ok());
        test_heap(result.unwrap_or(0), MemoryPermission::READ_WRITE);

        check!(set_heap_size(0).is_ok());
    });

    subcase(
        "svc::SetHeapSize: SetHeapSize cannot remove read-only heap",
        || {
            let result = set_heap_size(SIZE);
            check!(result.is_ok());
            let address = result.unwrap_or(0);

            check!(query_memory(address).is_ok());
            test_heap(address, MemoryPermission::READ_WRITE);

            check!(set_memory_permission(address, SIZE, MemoryPermission::READ).is_ok());
            test_heap(address, MemoryPermission::READ);

            check!(set_heap_size(0) == Err(svc::INVALID_CURRENT_MEMORY));

            check!(set_memory_permission(address, SIZE, MemoryPermission::READ_WRITE).is_ok());
            test_heap(address, MemoryPermission::READ_WRITE);

            check!(set_heap_size(0).is_ok());
        },
    );

    subcase(
        "svc::SetHeapSize: Heap memory does not survive unmap/re-map",
        || {
            let result = set_heap_size(2 * SIZE);
            check!(result.is_ok());
            let Ok(address) = result else {
                return;
            };

            {
                // SAFETY: the heap has two blocks.
                let bytes = unsafe { heap(address, 2 * SIZE) };
                bytes[..SIZE].fill(0xAA);
                bytes[SIZE..].fill(0xBB);

                check!(bytes[SIZE] == 0xBB);
                check!(is_all_one_value(&bytes[SIZE..]));
            }

            check!(set_heap_size(SIZE).is_ok());

            {
                // SAFETY: the first block is still there.
                let bytes = unsafe { heap(address, SIZE) };
                check!(bytes[0] == 0xAA);
                check!(is_all_one_value(bytes));
            }

            check!(set_heap_size(2 * SIZE).is_ok());

            {
                // SAFETY: the heap has two blocks again.
                let bytes = unsafe { heap(address + SIZE, SIZE) };
                check!(bytes[0] == 0x00);
                check!(is_all_one_value(bytes));
            }

            check!(set_heap_size(0).is_ok());
        },
    );
}
