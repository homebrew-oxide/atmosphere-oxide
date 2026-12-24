// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Threads, locks, events, queues and memory for system modules.
//!
//! This crate stands on the calls of [`ams_svc_user`] and needs nothing else. It never allocates.
//! Every object has a fixed size and a `const` constructor if the kernel is not involved, so it works
//! in a `static`. Locks own their data, as in the standard library.
//!
//! - [`sync`] has the locks: [`Mutex`], [`RwLock`], [`ConditionVariable`], [`Semaphore`] and so on.
//! - [`Event`], [`TimerEvent`], [`InterruptEvent`] and [`SystemEvent`] are signals between threads,
//!   from the clock, from the hardware and between processes.
//! - [`MessageQueue`] passes values between threads.
//! - [`wait_any`] waits for several of these at once. See [`multi_wait`] for how that works without
//!   allocation.
//! - [`thread`] starts threads on stacks that are part of the program.
//! - [`LoanSlot`] lets other threads use a buffer of the caller.
//! - [`memory`] gets memory from the kernel and maps memory of other processes.
//!
//! Errors that mean a broken program panic, as upstream aborts. The panic handler can get the code
//! with [`abort_result`].
//!
//! Off the console the crate runs on [`ams_svc_user::simulation`]. Tests use it to go through waits,
//! timeouts and the order of threads step by step, without real time.

#![no_std]
#![deny(unsafe_code)]

#[cfg(not(target_os = "horizon"))]
extern crate std;

mod abort;
mod address_space;
mod cache;
mod event;
mod firmware;
#[allow(unsafe_code)]
mod loan;
#[allow(unsafe_code)]
pub mod memory;
#[allow(unsafe_code)]
pub mod multi_wait;
mod process;
mod queue;
mod random;
#[allow(unsafe_code)]
pub mod sync;
#[allow(unsafe_code)]
pub mod thread;
mod tick;
#[allow(unsafe_code)]
mod waiters;

pub use abort::{abort_result, abort_with, expect_success, set_out_of_memory};
pub use cache::flush_data_cache;
#[cfg(target_os = "horizon")]
pub use cache::flush_entire_data_cache;
pub use event::{ClearMode, Event, InterruptEvent, KernelEvent, SystemEvent, TimerEvent};
pub use firmware::{set_target_firmware, target_firmware};
pub use loan::LoanSlot;
pub use memory::{
    MemoryBlock, SharedMemory, TransferMemory, memory_heap_address, memory_heap_size,
    set_memory_heap_size, set_memory_permission, set_memory_uncached,
};
pub use multi_wait::{
    MultiWait, MultiWaitHolder, ReceiveError, reply_and_receive, try_wait_any, wait_any,
    wait_any_or_handles, wait_any_timeout,
};
pub use process::{
    current_process_id, current_program_id, free_thread_count, idle_tick_count, program_id,
};
pub use queue::{LightMessageQueue, MessageQueue};
pub use random::{fill_random, random_below, random_u64, random_uuid, uuid_from_sha1};
pub use sync::{
    Barrier, BusyMutex, ConditionVariable, LightEvent, LightSemaphore, Mutex, MutexGuard,
    RecursiveMutex, RwBusyMutex, RwLock, Semaphore, WaitStatus,
};
pub use tick::{
    system_tick, system_tick_frequency, system_tick_ordered, tick_to_time_span, time_span_to_tick,
};

/// The size of a page of memory.
#[doc(alias = "MemoryPageSize")]
pub const MEMORY_PAGE_SIZE: usize = 0x1000;
