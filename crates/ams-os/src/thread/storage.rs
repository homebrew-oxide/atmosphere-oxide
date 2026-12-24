// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::cell::UnsafeCell;
use core::fmt;
use core::mem::MaybeUninit;
use core::ops::Deref;

use ams_results::{Result, os, svc};
use ams_svc_user::{OwnedHandle, create_thread, exit_thread, start_thread, thread_id};
use ams_util::TimeSpan;

use super::record::{Stack, State, to_kernel_priority};
use super::{IdealCore, STACK_ALIGNMENT, Thread, sleep};
use crate::{abort_with, expect_success};

/// What a new thread looks like.
#[derive(Clone, Copy, Debug)]
pub struct ThreadOptions<'a> {
    pub name: &'a str,
    /// Zero is the highest priority for applications, and 31 the lowest. System modules can use
    /// some more on both sides.
    pub priority: i32,
    pub ideal_core: IdealCore,
}

impl<'a> ThreadOptions<'a> {
    /// The options for a thread on the default core of the process.
    pub const fn new(name: &'a str, priority: i32) -> Self {
        Self {
            name,
            priority,
            ideal_core: IdealCore::ProcessDefault,
        }
    }

    #[must_use]
    pub const fn on_core(mut self, core: IdealCore) -> Self {
        self.ideal_core = core;
        self
    }
}

#[repr(C, align(0x1000))]
struct StackMemory<const SIZE: usize>(UnsafeCell<[MaybeUninit<u8>; SIZE]>);

// SAFETY: Only the thread of a `ThreadSlot` touches the stack, and the state of the record next to it
// makes sure that there is one at a time.
unsafe impl<const SIZE: usize> Sync for StackMemory<SIZE> {}

impl<const SIZE: usize> StackMemory<SIZE> {
    const fn new() -> Self {
        const {
            assert!(SIZE > 0 && SIZE.is_multiple_of(STACK_ALIGNMENT));
        }
        Self(UnsafeCell::new([MaybeUninit::uninit(); SIZE]))
    }
}

/// The memory for one thread with a stack of `STACK_SIZE` bytes, a multiple of 0x1000.
pub type ThreadStorage<const STACK_SIZE: usize> = ThreadStorages<1, STACK_SIZE>;

/// The memory for `COUNT` threads with stacks of `STACK_SIZE` bytes, a multiple of 0x1000.
///
/// The records of the threads share a page after the stacks, so this needs less memory than one
/// [`ThreadStorage`] for each thread.
pub struct ThreadStorages<const COUNT: usize, const STACK_SIZE: usize> {
    stacks: [StackMemory<STACK_SIZE>; COUNT],
    threads: [Thread; COUNT],
}

impl<const COUNT: usize, const STACK_SIZE: usize> ThreadStorages<COUNT, STACK_SIZE> {
    pub const fn new() -> Self {
        Self {
            stacks: [const { StackMemory::new() }; COUNT],
            threads: [const { Thread::new() }; COUNT],
        }
    }

    /// Returns the memory for one thread.
    ///
    /// # Panics
    ///
    /// Panics if `index` is not less than `COUNT`.
    pub const fn slot(&'static self, index: usize) -> ThreadSlot<STACK_SIZE> {
        ThreadSlot {
            stack: &self.stacks[index],
            thread: &self.threads[index],
        }
    }

    /// Returns the memory of all threads.
    pub fn slots(&'static self) -> impl Iterator<Item = ThreadSlot<STACK_SIZE>> {
        (0..COUNT).map(|index| self.slot(index))
    }
}

impl<const STACK_SIZE: usize> ThreadStorage<STACK_SIZE> {
    /// Creates a thread, see [`ThreadSlot::create`].
    ///
    /// # Errors
    ///
    /// See [`ThreadSlot::create`].
    ///
    /// # Panics
    ///
    /// See [`ThreadSlot::create`].
    pub fn create<F>(&'static self, options: &ThreadOptions<'_>, main: F) -> Result<JoinHandle>
    where
        F: FnOnce() + Send + 'static,
    {
        self.slot(0).create(options, main)
    }

    /// Creates a thread and starts it.
    ///
    /// # Errors
    ///
    /// See [`ThreadSlot::create`].
    ///
    /// # Panics
    ///
    /// See [`ThreadSlot::create`].
    pub fn spawn<F>(&'static self, options: &ThreadOptions<'_>, main: F) -> Result<JoinHandle>
    where
        F: FnOnce() + Send + 'static,
    {
        self.slot(0).spawn(options, main)
    }
}

impl<const COUNT: usize, const STACK_SIZE: usize> Default for ThreadStorages<COUNT, STACK_SIZE> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const COUNT: usize, const STACK_SIZE: usize> fmt::Debug for ThreadStorages<COUNT, STACK_SIZE> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ThreadStorages")
            .field("threads", &self.threads)
            .finish_non_exhaustive()
    }
}

/// The memory for one thread in a [`ThreadStorages`].
#[derive(Clone, Copy)]
pub struct ThreadSlot<const STACK_SIZE: usize> {
    /// Only the thread of the record uses it.
    stack: &'static StackMemory<STACK_SIZE>,
    thread: &'static Thread,
}

impl<const STACK_SIZE: usize> ThreadSlot<STACK_SIZE> {
    /// Creates a thread that will run `main`, which moves to the start of its stack. The thread
    /// waits for [`JoinHandle::start`].
    ///
    /// The storage is free again when the thread was joined, or when it has ended after its handle
    /// was dropped.
    ///
    /// # Errors
    ///
    /// [`OUT_OF_RESOURCE`](os::OUT_OF_RESOURCE) if the kernel has no more threads.
    ///
    /// # Panics
    ///
    /// Panics if the storage is in use, or if the process may not use the priority or the core.
    #[doc(alias = "CreateThread")]
    pub fn create<F>(self, options: &ThreadOptions<'_>, main: F) -> Result<JoinHandle>
    where
        F: FnOnce() + Send + 'static,
    {
        const {
            assert!(align_of::<F>() <= STACK_ALIGNMENT);
            assert!(size_of::<F>() < STACK_SIZE / 2, "no room for the closure");
        }
        let thread = self.thread;
        if thread.is_detached()
            && thread.change_state(State::Terminated, State::DestroyedBeforeStarted)
        {
            destroy(thread);
        }
        let is_free = thread.change_state(State::Unused, State::Created);
        assert!(is_free, "the storage is in use");

        let original = self.stack.0.get().cast::<u8>();
        let offset = main_offset::<F>(STACK_SIZE);
        let main_on_stack = original.wrapping_add(offset).cast::<F>();
        // SAFETY: The state shows that no thread uses the stack, and nobody else can take it now.
        // The offset is inside of the stack and aligned for the closure.
        unsafe { main_on_stack.write(main) };

        let result = mirror_stack(original, STACK_SIZE).and_then(|start| {
            let argument = core::ptr::from_ref(thread).expose_provenance();
            let handle = create_with_retry(options, || {
                // SAFETY: The entry expects this record and the closure at this offset. The stack is
                // valid and unused until the thread has exited, which `destroy` waits for.
                unsafe {
                    create_thread(
                        thread_entry::<F>,
                        argument,
                        start.wrapping_add(offset),
                        to_kernel_priority(options.priority),
                        options.ideal_core.raw(),
                    )
                }
            });
            let stack = Stack {
                original: original.addr(),
                start: start.expose_provenance(),
                size: STACK_SIZE,
            };
            handle
                .map(|handle| (handle, stack))
                .inspect_err(|_| remove_mirror(stack))
        });
        let (handle, stack) = result.inspect_err(|_| {
            // SAFETY: The closure is still there, and no thread will read it.
            unsafe { main_on_stack.drop_in_place() };
            thread.change_state(State::Created, State::Unused);
        })?;
        let handle = handle.into_raw();
        thread.set_up(handle, stack, options.priority, options.name);
        thread.set_id(expect_success(thread_id(handle)));
        thread.set_detached(false);
        Ok(JoinHandle { thread })
    }

    /// Creates a thread and starts it.
    ///
    /// # Errors
    ///
    /// See [`Self::create`].
    ///
    /// # Panics
    ///
    /// See [`Self::create`].
    pub fn spawn<F>(self, options: &ThreadOptions<'_>, main: F) -> Result<JoinHandle>
    where
        F: FnOnce() + Send + 'static,
    {
        self.create(options, main).inspect(JoinHandle::start)
    }
}

impl<const STACK_SIZE: usize> fmt::Debug for ThreadSlot<STACK_SIZE> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ThreadSlot")
            .field("thread", self.thread)
            .finish_non_exhaustive()
    }
}

/// Returns where the closure is on the stack. The stack of the thread grows down from there.
const fn main_offset<F>(stack_size: usize) -> usize {
    let align = if align_of::<F>() > 16 {
        align_of::<F>()
    } else {
        16
    };
    (stack_size - size_of::<F>()) & !(align - 1)
}

/// Threads that have ended may still have to give back their resources, so this tries again for
/// a while.
fn create_with_retry(
    options: &ThreadOptions<'_>,
    create: impl Fn() -> Result<OwnedHandle>,
) -> Result<OwnedHandle> {
    const ATTEMPTS: usize = 10;
    const DELAY: TimeSpan = TimeSpan::from_millis(10);

    for attempt in 1..=ATTEMPTS {
        match create() {
            Ok(handle) => return Ok(handle),
            Err(svc::OUT_OF_RESOURCE) if attempt < ATTEMPTS => sleep(DELAY),
            Err(svc::OUT_OF_RESOURCE) => break,
            Err(svc::INVALID_PRIORITY) => panic!("invalid priority {}", options.priority),
            Err(error) => abort_with(error),
        }
    }
    Err(os::OUT_OF_RESOURCE)
}

#[doc(alias = "InvokeThread")]
extern "C-unwind" fn thread_entry<F: FnOnce()>(argument: usize) -> ! {
    // SAFETY: The argument is the record from `create`, which lives forever.
    let thread: &'static Thread = unsafe { &*core::ptr::with_exposed_provenance(argument) };
    thread.enter();

    let Stack { start, size, .. } = thread.stack();
    let main = core::ptr::with_exposed_provenance::<F>(start + main_offset::<F>(size));
    // SAFETY: `create` has put the closure there, and only this reads it.
    let main = unsafe { main.read() };
    match thread.state() {
        State::Started => main(),
        _ => drop(main),
    }

    thread.terminate();
    // SAFETY: Nothing on this stack is borrowed, because the closure and everything it created are
    // gone.
    unsafe { exit_thread() }
}

/// Waits for the end of a thread and gives back what it used.
#[doc(alias = "DestroyThread")]
fn destroy(thread: &'static Thread) {
    if thread.change_state(State::Created, State::DestroyedBeforeStarted) {
        // Only the thread can drop its closure.
        expect_success(start_thread(thread.handle()));
    }
    thread.wait_for_exit(None);
    remove_mirror(thread.stack());
    // SAFETY: The record was the owner of the handle, and clearing it removes the last copy.
    drop(unsafe { OwnedHandle::from_raw(thread.handle()) });
    thread.clear();
}

/// Owns a thread, and dereferences to its [`Thread`].
///
/// Dropping it lets the thread run on. A thread that has not started never will, and the drop waits
/// until it is gone.
#[derive(Debug)]
pub struct JoinHandle {
    thread: &'static Thread,
}

impl JoinHandle {
    /// Lets the thread run.
    ///
    /// # Panics
    ///
    /// Panics if it was started already.
    #[doc(alias = "StartThread")]
    pub fn start(&self) {
        let is_new = self.thread.change_state(State::Created, State::Started);
        assert!(is_new, "started twice");
        expect_success(start_thread(self.thread.handle()));
    }

    /// Waits for the end of the thread.
    #[doc(alias = "WaitThread")]
    pub fn wait(&self) {
        self.thread.wait_for_exit(None);
    }

    /// Returns whether the thread has ended.
    #[doc(alias = "TryWaitThread")]
    pub fn try_wait(&self) -> bool {
        self.thread.wait_for_exit(Some(TimeSpan::ZERO))
    }

    /// Waits for the end of the thread, or keeps it from ever starting, and frees its storage.
    pub fn join(self) {
        let thread = self.thread;
        core::mem::forget(self);
        destroy(thread);
    }
}

impl Deref for JoinHandle {
    type Target = Thread;

    fn deref(&self) -> &Thread {
        self.thread
    }
}

impl Drop for JoinHandle {
    fn drop(&mut self) {
        match self.thread.state() {
            State::Created => destroy(self.thread),
            _ => self.thread.set_detached(true),
        }
    }
}

/// Maps a stack to a place with unmapped pages around it, where running out of it is an error and
/// nothing else in the program points to.
#[cfg(target_os = "horizon")]
#[doc(alias = "CreateAliasStackUnsafe")]
#[doc(alias = "MapAliasStack")]
fn mirror_stack(original: *mut u8, size: usize) -> Result<*mut u8> {
    use crate::address_space::AddressSpace;
    use crate::random::random_for_address;
    use ams_svc_user::map_memory;
    use core::ptr::with_exposed_provenance_mut;

    let address = AddressSpace::for_stacks().map_at_random_address(
        size,
        0,
        &mut random_for_address,
        |address| {
            // SAFETY: The stack belongs to the caller, who does not touch it until the mapping is
            // gone again. The destination is free, or this fails.
            let result =
                unsafe { map_memory(with_exposed_provenance_mut(address), original, size) };
            if let Err(svc::INVALID_CURRENT_MEMORY | svc::INVALID_MEMORY_REGION) = result {
                return Err(os::INVALID_CURRENT_MEMORY_STATE);
            }
            expect_success(result);
            Ok(())
        },
        |address| {
            remove_mirror(Stack {
                original: original.addr(),
                start: address,
                size,
            });
        },
    );
    address.map(with_exposed_provenance_mut)
}

#[cfg(target_os = "horizon")]
#[doc(alias = "DeleteAliasStackUnsafe")]
#[doc(alias = "UnmapAliasStack")]
fn remove_mirror(stack: Stack) {
    use core::ptr::with_exposed_provenance_mut;

    // SAFETY: The mapping comes from `mirror_stack`, and no thread runs on it.
    expect_success(unsafe {
        ams_svc_user::unmap_memory(
            with_exposed_provenance_mut(stack.start),
            with_exposed_provenance_mut(stack.original),
            stack.size,
        )
    });
}

/// Threads of the simulation run on stacks of the host.
#[cfg(not(target_os = "horizon"))]
fn mirror_stack(original: *mut u8, _size: usize) -> Result<*mut u8> {
    Ok(original)
}

#[cfg(not(target_os = "horizon"))]
fn remove_mirror(_stack: Stack) {}
