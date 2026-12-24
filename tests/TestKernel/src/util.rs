// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What several cases use.

use alloc::boxed::Box;
use core::cell::UnsafeCell;
use core::ops::Deref;
use core::sync::atomic::Ordering::{Relaxed, SeqCst};
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize};

use ams_svc_user::lp64::SecureMonitorArguments;
use ams_svc_user::{
    Handle, InfoType, MemoryInfo, MemoryPermission, MemoryState, OwnedHandle, THREAD_HANDLE_WORD,
    TICKS_PER_SECOND, call_secure_monitor, create_thread, exit_thread, info, query_memory,
    set_heap_size, sleep_thread, start_thread, system_tick, wait_synchronization_single,
    with_thread_local_region,
};
use ams_test_harness::check;

pub const NUM_CORES: usize = 4;
pub const PAGE_SIZE: usize = 0x1000;

pub const MICROSECOND: i64 = 1_000;
pub const MILLISECOND: i64 = 1_000 * MICROSECOND;
pub const SECOND: i64 = 1_000 * MILLISECOND;

/// The priority of the main thread, and of most others.
pub const PRIORITY: i32 = 44;

const NUM_STACKS: usize = 12;

#[repr(C, align(0x1000))]
struct Stacks([UnsafeCell<[u8; 0x4000]>; NUM_STACKS]);

// SAFETY: Only the thread that owns a stack uses it.
#[allow(unsafe_code)]
unsafe impl Sync for Stacks {}

static STACKS: Stacks = Stacks([const { UnsafeCell::new([0; _]) }; _]);
static IS_USED: [AtomicBool; NUM_STACKS] = [const { AtomicBool::new(false) }; _];

struct Job {
    body: Box<dyn Fn() + Send + Sync>,
    /// The handle of the thread.
    handle: AtomicU32,
}

/// The first function of a thread. The job stays valid until the end of the thread.
#[allow(unsafe_code)]
extern "C-unwind" fn run_job(job: usize) -> ! {
    // SAFETY: `Thread` keeps the job until this thread has ended.
    let job = unsafe { &*core::ptr::with_exposed_provenance::<Job>(job) };
    // Locks need the handle.
    let handle = job.handle.load(SeqCst);
    with_thread_local_region(|region| region.user[THREAD_HANDLE_WORD].store(handle, Relaxed));
    (job.body)();
    // SAFETY: Nothing on this stack needs a destructor.
    unsafe { exit_thread() }
}

/// A thread with one of the stacks of the program.
pub struct Thread {
    handle: OwnedHandle,
    stack: usize,
    job: *mut Job,
}

impl Thread {
    /// Creates a thread that does not run yet.
    ///
    /// # Panics
    ///
    /// Panics if there is no free stack, or if the kernel does not create a thread.
    #[allow(unsafe_code)]
    pub fn new(core: usize, priority: i32, body: impl Fn() + Send + Sync + 'static) -> Self {
        let stack = IS_USED.iter().position(|used| !used.swap(true, SeqCst));
        let stack = stack.expect("there is a free stack");
        let job = Box::into_raw(Box::new(Job {
            body: Box::new(body),
            handle: AtomicU32::new(0),
        }));
        let top = STACKS.0[stack].get().wrapping_add(1).cast();
        // SAFETY: The stack is free and belongs to the thread from here on. The job lives until the
        // thread has ended.
        let handle =
            unsafe { create_thread(run_job, job.expose_provenance(), top, priority, core as i32) };
        let handle = handle.expect("the kernel creates a thread");
        // SAFETY: Both sides only share the job, and the thread does not run yet.
        let own_handle = unsafe { &(*job).handle };
        own_handle.store(handle.raw().0, SeqCst);
        Self { handle, stack, job }
    }

    /// Creates a thread and starts it.
    pub fn start(core: usize, priority: i32, body: impl Fn() + Send + Sync + 'static) -> Self {
        let thread = Self::new(core, priority, body);
        thread.run();
        thread
    }

    pub fn run(&self) {
        check!(start_thread(self.handle.raw()).is_ok());
    }

    pub fn handle(&self) -> Handle {
        self.handle.raw()
    }

    /// Waits for the end of the thread. A thread that does not end keeps its stack.
    #[allow(unsafe_code)]
    pub fn join(self) {
        if check!(wait_synchronization_single(self.handle.raw(), 5 * SECOND).is_ok()) {
            // SAFETY: The thread was the only one that used the job, and it has ended.
            drop(unsafe { Box::from_raw(self.job) });
            IS_USED[self.stack].store(false, SeqCst);
        }
    }
}

/// Waits until something is true, and returns whether that happened within five seconds.
pub fn wait_until(condition: impl Fn() -> bool) -> bool {
    let end = system_tick() + 5 * TICKS_PER_SECOND;
    while !condition() {
        if system_tick() > end {
            return false;
        }
        sleep_thread(100 * MICROSECOND);
    }
    true
}

pub fn own_info(kind: InfoType) -> u64 {
    info(kind, Handle::CURRENT_PROCESS, 0).expect("every process has this")
}

/// Addresses that belong to one value. The memory behind them changes.
pub struct Area {
    address: *mut u8,
    size: usize,
}

impl Area {
    /// Takes addresses without memory, in the region where every kind of mapping is allowed.
    pub fn new(size: usize) -> Self {
        const ALIGNMENT: usize = 0x20_0000;
        /// Everything below belongs to an earlier area.
        static NEXT: AtomicUsize = AtomicUsize::new(0);

        let region = own_info(InfoType::STACK_REGION_ADDRESS) as usize + ALIGNMENT;
        let mut address = NEXT.load(SeqCst).max(region);
        loop {
            address = address.next_multiple_of(ALIGNMENT);
            let (block, _) = query_memory(address).expect("every address has a state");
            let end = (block.base_address + block.size) as usize;
            if block.state == MemoryState::FREE && address + size <= end {
                break;
            }
            address = end;
        }
        NEXT.store(address + size, SeqCst);
        Self {
            address: core::ptr::with_exposed_provenance_mut(address),
            size,
        }
    }

    pub fn address(&self) -> *mut u8 {
        self.address
    }

    pub fn size(&self) -> usize {
        self.size
    }

    /// Returns the block of memory at the start.
    pub fn block(&self) -> MemoryInfo {
        let (block, _) = query_memory(self.address.addr()).expect("every address has a state");
        block
    }

    /// Returns the first byte if it is readable.
    #[allow(unsafe_code)]
    pub fn read(&self) -> Option<u8> {
        let is_readable = self.block().permission.contains(MemoryPermission::READ);
        // SAFETY: There is memory, and only this value uses it.
        is_readable.then(|| unsafe { self.address.read_volatile() })
    }

    /// Changes the first byte and returns whether it is writable.
    #[allow(unsafe_code)]
    pub fn write(&self, value: u8) -> bool {
        let access = MemoryPermission::READ_WRITE;
        let is_writable = self.block().permission.contains(access);
        if is_writable {
            // SAFETY: As in `read`.
            unsafe { self.address.write_volatile(value) };
        }
        is_writable
    }
}

/// Memory of the kernel heap. There can be only one at a time.
pub struct Heap(Area);

static HAS_HEAP: AtomicBool = AtomicBool::new(false);

impl Heap {
    /// # Panics
    ///
    /// Panics if there is a heap already, or no memory for one.
    #[allow(unsafe_code)]
    pub fn new(size: usize) -> Self {
        assert!(!HAS_HEAP.swap(true, SeqCst), "there is a heap");
        // SAFETY: Only this type changes the heap of the kernel, and there is none.
        let address = unsafe { set_heap_size(size) }.expect("there is memory");
        Self(Area { address, size })
    }

    /// # Panics
    ///
    /// Panics if some of the memory is not writable.
    #[allow(unsafe_code)]
    pub fn bytes(&mut self) -> &mut [u8] {
        let block = self.0.block();
        let is_whole = block.size == self.0.size as u64;
        assert!(is_whole && block.permission == MemoryPermission::READ_WRITE);
        // SAFETY: There is memory, the kernel has cleared it, and it belongs to this value.
        unsafe { core::slice::from_raw_parts_mut(self.0.address, self.0.size) }
    }

    /// Changes the size and keeps what is still in it.
    #[allow(unsafe_code)]
    pub fn resize(&mut self, size: usize) {
        // SAFETY: This borrows the heap, so nothing refers to its memory.
        let address = unsafe { set_heap_size(size) };
        check!(address == Ok(self.0.address));
        self.0.size = size;
    }
}

impl Deref for Heap {
    type Target = Area;

    fn deref(&self) -> &Area {
        &self.0
    }
}

impl Drop for Heap {
    fn drop(&mut self) {
        self.resize(0);
        HAS_HEAP.store(false, SeqCst);
    }
}

/// Turns the console off.
#[allow(unsafe_code)]
pub fn turn_off() -> ! {
    const SET_CONFIG: u64 = 0xC300_0401;
    const NEEDS_SHUTDOWN: u64 = 65002;
    let mut arguments = SecureMonitorArguments {
        r: [SET_CONFIG, NEEDS_SHUTDOWN, 0, 1, 0, 0, 0, 0],
    };
    // SAFETY: This only ends everything.
    unsafe { call_secure_monitor(&mut arguments) };
    loop {
        sleep_thread(SECOND);
    }
}
