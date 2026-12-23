// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;
use core::marker::PhantomData;
use core::mem;
use core::ops::{Deref, DerefMut};

use ams_fs::{BufferAttribute, BufferManager, CacheHandle};
use ams_os::thread::{self, ThreadLocalSlot};
use ams_os::{Mutex, expect_success};
use ams_results::{Result, fs};
use ams_util::TimeSpan;

const RETRY_WAIT: TimeSpan = TimeSpan::from_millis(10);

/// Calls `f` until it does not fail with
/// [`BUFFER_ALLOCATION_FAILED`](fs::BUFFER_ALLOCATION_FAILED).
#[doc(alias = "DoContinuouslyUntilBufferIsAllocated")]
pub fn retry_until_allocated<T>(f: impl FnMut() -> Result<T>) -> Result<T> {
    retry_until_allocated_with(f, || Ok(()))
}

/// Like [`retry_until_allocated`], and calls `on_failure` before it waits.
///
/// # Errors
///
/// The error of `on_failure`, which ends the attempts, or any other error of `f`.
#[doc(alias = "DoContinuouslyUntilBufferIsAllocated")]
pub fn retry_until_allocated_with<T>(
    mut f: impl FnMut() -> Result<T>,
    mut on_failure: impl FnMut() -> Result,
) -> Result<T> {
    loop {
        match f() {
            Err(error) if error.code() == fs::BUFFER_ALLOCATION_FAILED => {
                on_failure()?;
                thread::sleep(RETRY_WAIT);
            }
            result => return result,
        }
    }
}

/// What a thread does when the buffer manager has no memory. It is zero for a thread without a
/// context.
#[doc(alias = "g_buffer_manager_context_tls_slot")]
static CONTEXT: Mutex<Option<ThreadLocalSlot>> = Mutex::new(None);

const CONTEXT_FAILS: usize = 1;
const CONTEXT_BLOCKS: usize = 2;

fn with_context<R>(f: impl FnOnce(&ThreadLocalSlot) -> R) -> R {
    let mut context = CONTEXT.lock();
    f(context.get_or_insert_with(|| expect_success(ThreadLocalSlot::new(None))))
}

/// Gives the current thread a context until this is dropped. It starts as a copy of the one from
/// before.
#[doc(alias = "ScopedBufferManagerContextRegistration")]
#[doc(alias = "RegisterBufferManagerContext")]
#[must_use = "the context ends when this is dropped"]
pub struct ScopedBufferManagerContext {
    old: usize,
    /// The context belongs to one thread.
    not_send: PhantomData<*const ()>,
}

impl ScopedBufferManagerContext {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        let old = with_context(|context| {
            let old = context.get();
            context.set(old.max(CONTEXT_FAILS));
            old
        });
        Self {
            old,
            not_send: PhantomData,
        }
    }
}

impl Drop for ScopedBufferManagerContext {
    fn drop(&mut self) {
        with_context(|context| context.set(self.old));
    }
}

impl fmt::Debug for ScopedBufferManagerContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScopedBufferManagerContext")
            .finish_non_exhaustive()
    }
}

/// Lets [`allocate_buffer`] wait for memory on this thread, until the current
/// [`ScopedBufferManagerContext`] ends. Without one it does nothing.
#[doc(alias = "EnableBlockingBufferManagerAllocation")]
pub fn enable_blocking_allocation() {
    with_context(|context| {
        if context.get() != 0 {
            context.set(CONTEXT_BLOCKS);
        }
    });
}

/// A buffer that goes back to its manager when it is dropped.
pub struct ManagedBuffer<'a> {
    manager: &'a dyn BufferManager,
    buffer: &'static mut [u8],
}

impl<'a> ManagedBuffer<'a> {
    /// Takes a buffer that is from `manager`.
    pub fn new(manager: &'a dyn BufferManager, buffer: &'static mut [u8]) -> Self {
        Self { manager, buffer }
    }

    /// Returns the buffer, which nobody frees any more.
    pub fn into_inner(mut self) -> &'static mut [u8] {
        mem::take(&mut self.buffer)
    }

    /// Keeps the content until the memory is needed for something else.
    pub fn register_cache(self, attribute: BufferAttribute) -> CacheHandle {
        self.manager.register_cache(self.into_inner(), attribute)
    }
}

impl Drop for ManagedBuffer<'_> {
    fn drop(&mut self) {
        if !self.buffer.is_empty() {
            self.manager.deallocate_buffer(mem::take(&mut self.buffer));
        }
    }
}

impl Deref for ManagedBuffer<'_> {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        self.buffer
    }
}

impl DerefMut for ManagedBuffer<'_> {
    fn deref_mut(&mut self) -> &mut [u8] {
        self.buffer
    }
}

impl fmt::Debug for ManagedBuffer<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ManagedBuffer")
            .field("size", &self.buffer.len())
            .finish_non_exhaustive()
    }
}

/// Allocates a buffer of at least `size` bytes. It waits for memory if the context of the thread says
/// so.
///
/// # Errors
///
/// [`BUFFER_ALLOCATION_FAILED`](fs::BUFFER_ALLOCATION_FAILED) if there is no memory.
#[doc(alias = "AllocateBufferUsingBufferManagerContext")]
pub fn allocate_buffer(
    manager: &dyn BufferManager,
    size: usize,
    attribute: BufferAttribute,
) -> Result<ManagedBuffer<'_>> {
    let allocate = || {
        manager
            .allocate_buffer(size, attribute)
            .map(|buffer| ManagedBuffer::new(manager, buffer))
            .filter(|buffer| buffer.len() >= size)
            .ok_or(fs::BUFFER_ALLOCATION_FAILED)
    };
    match with_context(ThreadLocalSlot::get) {
        CONTEXT_BLOCKS => retry_until_allocated(allocate),
        _ => allocate(),
    }
}
