// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What several cases use, and the calls that are unsafe.

use core::sync::atomic::Ordering::SeqCst;

use ams_os::system_tick;
use ams_results::Result;
use ams_svc::{
    HEAP_SIZE_ALIGNMENT, Handle, MemoryAttribute, MemoryPermission, MemoryState, TICKS_PER_SECOND,
};
use ams_svc_user::{
    OwnedHandle, query_memory, synchronize_preemption_state, with_thread_local_region,
};
use ams_test_harness::check;

pub const NUM_CORES: i32 = 4;
pub const HIGHEST_TEST_PRIORITY: i32 = 32;
pub const LOWEST_TEST_PRIORITY: i32 = ams_svc::LOWEST_THREAD_PRIORITY;
pub const PAGE_SIZE: usize = ams_os::MEMORY_PAGE_SIZE;

const DPC_MANAGER_NORMAL_THREAD_PRIORITY: i32 = 59;
const DPC_MANAGER_PREEMPTION_THREAD_PRIORITY: i32 = 63;

/// The time slice of the scheduler, in nanoseconds.
pub const PREEMPTION_TIME_NS: i64 = 10_000_000;

pub fn is_preemption_priority(core: i32, priority: i32) -> bool {
    priority
        == if core == NUM_CORES - 1 {
            DPC_MANAGER_PREEMPTION_THREAD_PRIORITY
        } else {
            DPC_MANAGER_NORMAL_THREAD_PRIORITY
        }
}

/// Pins the current thread, runs `f`, and unpins it.
pub fn do_with_thread_pinning(f: impl FnOnce()) {
    with_thread_local_region(|region| {
        check!(region.disable_count.load(SeqCst) == 0);
        check!(region.interrupt_flag.load(SeqCst) == 0);

        region.disable_count.store(1, SeqCst);

        // Long enough that preemption happens, which sets the interrupt flag. There must be no
        // supervisor call until the thread is unpinned.
        let minimum_ticks = 2 * (TICKS_PER_SECOND / (1_000_000_000 / PREEMPTION_TIME_NS)) + 2;
        let start = system_tick().0;
        while region.interrupt_flag.load(SeqCst) == 0 && system_tick().0 - start <= minimum_ticks {
            core::hint::spin_loop();
        }

        f();

        region.disable_count.store(0, SeqCst);
        let flag_while_pinned = region.interrupt_flag.load(SeqCst) != 0;
        if flag_while_pinned {
            synchronize_preemption_state();
        }
        let flag_after_unpin = region.interrupt_flag.load(SeqCst) != 0;

        check!(flag_while_pinned);
        check!(!flag_after_unpin);
    });
}

/// Checks that one mapping has all of a range.
pub fn test_memory_range(
    address: usize,
    size: usize,
    state: MemoryState,
    permission: MemoryPermission,
    attribute: MemoryAttribute,
) {
    let result = query_memory(address);
    check!(result.is_ok());
    let info = result.map(|(info, _)| info).unwrap_or_default();
    let (address, size) = (address as u64, size as u64);

    check!(info.base_address <= address);
    check!(info.base_address < address + size);
    check!(address + size <= info.base_address.wrapping_add(info.size));
    check!(info.state == state);
    check!(info.permission == permission);
    check!(info.attribute == attribute);
}

/// Resizes the heap of the kernel and returns its address.
#[allow(unsafe_code)]
pub fn set_heap_size(size: usize) -> Result<usize> {
    // SAFETY: the allocator of the program does not use this heap. Only the cases do, and they keep
    // no reference into it across a call.
    unsafe { ams_svc_user::set_heap_size(size) }.map(|address| address.addr())
}

/// Sets the permission of memory that a case owns, or of memory that the kernel has to refuse.
#[allow(unsafe_code)]
pub fn set_memory_permission(address: usize, size: usize, permission: MemoryPermission) -> Result {
    let address = core::ptr::without_provenance_mut(address);
    // SAFETY: the cases only take access away from buffers and heap memory that nothing else uses.
    // Where they name other memory, they expect an error or give back at least the old access.
    unsafe { ams_svc_user::set_memory_permission(address, size, permission) }
}

/// Creates a thread of a case. `entry` gets `argument`, and `stack_top` is the end of a page of the
/// heap of the case.
#[allow(unsafe_code)]
pub fn create_thread(
    entry: extern "C-unwind" fn(usize) -> !,
    argument: usize,
    stack_top: usize,
    priority: i32,
    core: i32,
) -> Option<OwnedHandle> {
    let stack_top = core::ptr::without_provenance_mut(stack_top);
    // SAFETY: the entries of the cases take any number, and every case waits for its threads before
    // it gives the stacks back.
    let thread = unsafe { ams_svc_user::create_thread(entry, argument, stack_top, priority, core) };
    check!(thread.is_ok());
    thread.ok()
}

/// Ends a thread that [`create_thread`] made.
#[allow(unsafe_code)]
pub fn exit_thread() -> ! {
    // SAFETY: the entries of the cases have nothing on the stack that needs a destructor.
    unsafe { ams_svc_user::exit_thread() }
}

pub fn raw(handle: &Option<OwnedHandle>) -> Handle {
    handle.as_ref().map_or(Handle::INVALID, OwnedHandle::raw)
}

/// Closes a handle and returns whether that worked.
pub fn close(handle: Option<OwnedHandle>) -> bool {
    handle.is_some_and(|handle| handle.close().is_ok())
}

/// Memory of the kernel heap, which goes back on drop.
pub struct ScopedHeap {
    address: usize,
    size: usize,
}

impl ScopedHeap {
    pub fn new(size: usize) -> Self {
        let size = size.next_multiple_of(HEAP_SIZE_ALIGNMENT);
        let result = set_heap_size(size);
        check!(result.is_ok());
        Self {
            address: result.unwrap_or(0),
            size,
        }
    }

    pub fn address(&self) -> usize {
        self.address
    }

    pub fn size(&self) -> usize {
        self.size
    }
}

impl Drop for ScopedHeap {
    fn drop(&mut self) {
        check!(set_heap_size(0).is_ok());
    }
}
