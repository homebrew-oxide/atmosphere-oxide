// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::mem::offset_of;
use core::sync::atomic::{
    AtomicBool, AtomicI16, AtomicPtr, AtomicU8, AtomicU16, AtomicU32, AtomicU64, AtomicUsize,
    Ordering::{Relaxed, SeqCst},
};
use core::{fmt, ptr};

use ams_results::svc;
use ams_svc::{Handle, ThreadActivity, WAIT_INFINITE};
use ams_svc_user::{
    set_thread_activity, set_thread_priority, thread_core_mask, thread_priority,
    wait_synchronization_single,
};

use super::local::LocalValues;
use super::{MAX_SUSPEND_COUNT, NAME_SIZE};
use crate::multi_wait::{MultiWaitHolder, Source, Waitable};
use crate::sync::{CriticalSection, Mutex};
use crate::waiters::WaiterList;
use crate::{abort_with, expect_success};

/// The priority of the kernel for the priority zero.
#[doc(alias = "UserThreadPriorityOffset")]
const PRIORITY_OFFSET: i32 = 28;

/// What the homebrew library of the console knows about a thread. The thread variables of the
/// thread-local region point here.
#[derive(Debug, Default)]
#[repr(C)]
struct RuntimeRecord {
    handle: AtomicU32,
    owns_stack: AtomicBool,
    stack: AtomicUsize,
    stack_mirror: AtomicUsize,
    stack_size: AtomicUsize,
    local: AtomicUsize,
    next: AtomicUsize,
    prev_next: AtomicUsize,
}

const _: () = assert!(size_of::<RuntimeRecord>() == 0x38);

/// The state of a thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum State {
    #[doc(alias = "State_NotInitialized")]
    Unused = 0,
    #[doc(alias = "State_Initialized")]
    Created = 1,
    DestroyedBeforeStarted = 2,
    Started = 3,
    Terminated = 4,
}

impl State {
    const ALL: [Self; 5] = [
        Self::Unused,
        Self::Created,
        Self::DestroyedBeforeStarted,
        Self::Started,
        Self::Terminated,
    ];
}

/// The record of a thread.
///
/// The first part has the layout of upstream's record, from which the crash reporter and the debugger
/// read the name and the stack of a thread in another process. All fields are atomic, because
/// a record lives in a `static` and every thread can look at it.
#[repr(C)]
#[doc(alias = "ThreadType")]
pub struct Thread {
    /// Lists that work in another way here.
    unused_lists: [usize; 4],
    reserved: [usize; 4],
    state: AtomicU8,
    is_stack_mirrored: AtomicBool,
    was_registered_late: bool,
    suspend_count: AtomicU8,
    magic: AtomicU16,
    base_priority: AtomicI16,
    version: u16,
    name: [AtomicU8; NAME_SIZE],
    name_pointer: AtomicPtr<AtomicU8>,
    id: AtomicU64,
    original_stack: AtomicUsize,
    stack: AtomicUsize,
    stack_size: AtomicUsize,
    entry: AtomicUsize,
    fibers: [usize; 2],
    argument: AtomicUsize,
    /// Held while the priority or the suspend count changes.
    lock: CriticalSection,
    unused_condition: u32,
    ipc_inline_context: AtomicUsize,
    runtime_pointer: AtomicPtr<RuntimeRecord>,
    runtime: RuntimeRecord,

    /// The end of the common layout.
    pub(super) local: LocalValues,
    waiters: Mutex<WaiterList>,
    /// Nobody will join the thread.
    is_detached: AtomicBool,
}

const _: () = {
    assert!(offset_of!(Thread, state) == 0x40);
    assert!(offset_of!(Thread, magic) == 0x44);
    assert!(offset_of!(Thread, version) == 0x48);
    assert!(offset_of!(Thread, name) == 0x4A);
    assert!(offset_of!(Thread, name_pointer) == 0x70);
    assert!(offset_of!(Thread, id) == 0x78);
    assert!(offset_of!(Thread, stack) == 0x88);
    assert!(offset_of!(Thread, stack_size) == 0x90);
    assert!(offset_of!(Thread, argument) == 0xB0);
    assert!(offset_of!(Thread, ipc_inline_context) == 0xC0);
    assert!(offset_of!(Thread, runtime_pointer) == 0xC8);
    assert!(offset_of!(Thread, runtime) == 0xD0);
};

/// Where a thread runs.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Stack {
    /// The memory of the program.
    pub original: usize,
    /// Where the thread sees that memory.
    pub start: usize,
    pub size: usize,
}

impl Thread {
    const MAGIC: u16 = 0xF5A5;
    const MAGIC_DESTROYED: u16 = 0xCCCC;

    pub(super) const fn new() -> Self {
        Self {
            unused_lists: [0; 4],
            reserved: [0; 4],
            state: AtomicU8::new(State::Unused as u8),
            is_stack_mirrored: AtomicBool::new(false),
            was_registered_late: false,
            suspend_count: AtomicU8::new(0),
            magic: AtomicU16::new(0),
            base_priority: AtomicI16::new(0),
            version: 0,
            name: [const { AtomicU8::new(0) }; NAME_SIZE],
            name_pointer: AtomicPtr::new(ptr::null_mut()),
            id: AtomicU64::new(0),
            original_stack: AtomicUsize::new(0),
            stack: AtomicUsize::new(0),
            stack_size: AtomicUsize::new(0),
            entry: AtomicUsize::new(0),
            fibers: [0; 2],
            argument: AtomicUsize::new(0),
            lock: CriticalSection::new(),
            unused_condition: 0,
            ipc_inline_context: AtomicUsize::new(0),
            runtime_pointer: AtomicPtr::new(ptr::null_mut()),
            runtime: RuntimeRecord {
                handle: AtomicU32::new(0),
                owns_stack: AtomicBool::new(false),
                stack: AtomicUsize::new(0),
                stack_mirror: AtomicUsize::new(0),
                stack_size: AtomicUsize::new(0),
                local: AtomicUsize::new(0),
                next: AtomicUsize::new(0),
                prev_next: AtomicUsize::new(0),
            },
            local: LocalValues::new(),
            waiters: Mutex::new(WaiterList::new()),
            is_detached: AtomicBool::new(false),
        }
    }

    /// Fills the record of a new thread.
    #[doc(alias = "SetupThreadObjectUnsafe")]
    pub(super) fn set_up(&'static self, handle: Handle, stack: Stack, priority: i32, name: &str) {
        self.magic.store(Self::MAGIC, Relaxed);
        self.is_stack_mirrored
            .store(stack.start != stack.original, Relaxed);
        self.suspend_count.store(0, Relaxed);
        self.base_priority.store(priority as i16, Relaxed);
        self.original_stack.store(stack.original, Relaxed);
        self.stack.store(stack.start, Relaxed);
        self.stack_size.store(stack.size, Relaxed);
        self.ipc_inline_context.store(0, Relaxed);
        self.runtime.handle.store(handle.0, Relaxed);
        self.runtime.stack.store(stack.original, Relaxed);
        self.runtime.stack_mirror.store(stack.start, Relaxed);
        self.runtime.stack_size.store(stack.size, Relaxed);
        self.runtime_pointer
            .store((&raw const self.runtime).cast_mut(), Relaxed);
        self.name_pointer
            .store(self.name.as_ptr().cast_mut(), Relaxed);
        self.set_name(name);
    }

    pub(super) fn set_id(&self, id: u64) {
        self.id.store(id, Relaxed);
    }

    /// Marks the record as free.
    pub(super) fn clear(&self) {
        self.name[0].store(0, Relaxed);
        self.magic.store(Self::MAGIC_DESTROYED, Relaxed);
        self.runtime.handle.store(Handle::INVALID.0, Relaxed);
        self.state.store(State::Unused as u8, SeqCst);
    }

    pub(super) fn is_detached(&self) -> bool {
        self.is_detached.load(SeqCst)
    }

    pub(super) fn set_detached(&self, is_detached: bool) {
        self.is_detached.store(is_detached, SeqCst);
    }

    pub(super) fn state(&self) -> State {
        State::ALL[usize::from(self.state.load(SeqCst))]
    }

    /// Changes the state if it is `from`.
    pub(super) fn change_state(&self, from: State, to: State) -> bool {
        self.state
            .compare_exchange(from as u8, to as u8, SeqCst, SeqCst)
            .is_ok()
    }

    /// Tells everybody that the thread is done. It must not do anything else but exit afterwards.
    #[doc(alias = "CleanupThread")]
    pub(super) fn terminate(&self) {
        self.local.destroy();
        let waiters = self.waiters.lock();
        self.state.store(State::Terminated as u8, SeqCst);
        waiters.wake_all();
    }

    pub(super) fn stack(&self) -> Stack {
        Stack {
            original: self.original_stack.load(Relaxed),
            start: self.stack.load(Relaxed),
            size: self.stack_size.load(Relaxed),
        }
    }

    /// Returns the handle, which is only open while the thread exists.
    pub fn handle(&self) -> Handle {
        Handle(self.runtime.handle.load(Relaxed))
    }

    /// Returns the ID that the thread has in the whole system.
    #[doc(alias = "GetThreadId")]
    pub fn id(&self) -> u64 {
        self.id.load(Relaxed)
    }

    /// Returns the start and the size of the stack.
    #[doc(alias = "GetThreadStackInfo")]
    #[doc(alias = "GetCurrentStackInfo")]
    pub fn stack_region(&self) -> (usize, usize) {
        let stack = self.stack();
        (stack.start, stack.size)
    }

    /// Returns the name, up to the first change that happens at the same time.
    #[doc(alias = "GetThreadNamePointer")]
    pub fn name(&self) -> ThreadName {
        ThreadName(self.name.each_ref().map(|byte| byte.load(Relaxed)))
    }

    /// Sets the name. Only the first 31 bytes of it count.
    #[doc(alias = "SetThreadName")]
    #[doc(alias = "SetThreadNamePointer")]
    pub fn set_name(&self, name: &str) {
        let name = &name[..name.floor_char_boundary(NAME_SIZE - 1)];
        let bytes = name.bytes().chain(core::iter::repeat(0));
        for (target, byte) in self.name.iter().zip(bytes) {
            target.store(byte, Relaxed);
        }
    }

    /// Returns the priority that was set for the thread.
    #[doc(alias = "GetThreadPriority")]
    pub fn priority(&self) -> i32 {
        self.base_priority.load(Relaxed).into()
    }

    /// Returns the priority that the thread has now, which is higher while it holds a lock that
    /// a thread with a higher priority waits for.
    #[doc(alias = "GetThreadCurrentPriority")]
    pub fn current_priority(&self) -> i32 {
        from_kernel_priority(expect_success(thread_priority(self.handle())))
    }

    /// Sets the priority and returns the old one. Zero is the highest one for applications, and
    /// 31 the lowest.
    ///
    /// # Panics
    ///
    /// Panics if the process may not use the priority, or if the thread is gone.
    #[doc(alias = "ChangeThreadPriority")]
    pub fn set_priority(&self, priority: i32) -> i32 {
        self.lock.lock();
        let kernel_priority = to_kernel_priority(priority).cast_unsigned();
        let result = set_thread_priority(self.handle(), kernel_priority);
        let old = self.base_priority.swap(priority as i16, Relaxed);
        self.lock.unlock();
        expect_success(result);
        old.into()
    }

    /// Returns the ideal core, if there is one, and the cores that the thread may use.
    #[doc(alias = "GetThreadCoreMask")]
    pub fn core_mask(&self) -> (Option<u8>, u64) {
        let (ideal, mask) = expect_success(thread_core_mask(self.handle()));
        (u8::try_from(ideal).ok(), mask)
    }

    /// Sets the ideal core and the cores that the thread may use, with one bit for each.
    ///
    /// # Panics
    ///
    /// Panics if the process may not use one of the cores, or if the ideal core is not one of them.
    #[cfg(target_os = "horizon")]
    #[doc(alias = "SetThreadCoreMask")]
    pub fn set_core_mask(&self, ideal: super::IdealCore, mask: u64) {
        let ideal = ideal.raw();
        expect_success(ams_svc_user::set_thread_core_mask(
            self.handle(),
            ideal,
            mask,
        ));
    }

    /// Stops the thread until [`Self::resume`] was called as often. Returns how often it was
    /// suspended already.
    ///
    /// # Panics
    ///
    /// Panics if the thread does not run, or if it is suspended too often.
    #[doc(alias = "SuspendThread")]
    pub fn suspend(&self) -> u8 {
        assert_eq!(self.state(), State::Started);
        self.change_suspend_count(|count| {
            assert!(count < MAX_SUSPEND_COUNT, "suspended too often");
            (count + 1, (count == 0).then_some(ThreadActivity::PAUSED))
        })
    }

    /// Undoes one call to [`Self::suspend`]. Returns how often the thread was suspended.
    #[doc(alias = "ResumeThread")]
    pub fn resume(&self) -> u8 {
        self.change_suspend_count(|count| {
            let activity = (count == 1).then_some(ThreadActivity::RUNNABLE);
            (count.saturating_sub(1), activity)
        })
    }

    fn change_suspend_count(&self, change: impl FnOnce(u8) -> (u8, Option<ThreadActivity>)) -> u8 {
        self.lock.lock();
        let old = self.suspend_count.load(Relaxed);
        let (new, activity) = change(old);
        self.suspend_count.store(new, Relaxed);
        let result = activity.map_or(Ok(()), |activity| {
            set_thread_activity(self.handle(), activity)
        });
        self.lock.unlock();
        expect_success(result);
        old
    }

    #[doc(alias = "GetThreadSuspendCount")]
    pub fn suspend_count(&self) -> u8 {
        self.suspend_count.load(Relaxed)
    }

    /// Returns the value that every request of the thread carries to the services it calls.
    #[doc(alias = "sf_inline_context")]
    pub fn ipc_inline_context(&self) -> u32 {
        self.ipc_inline_context.load(Relaxed) as u32
    }

    /// Sets the value from [`Self::ipc_inline_context`] and returns the old one.
    pub fn set_ipc_inline_context(&self, context: u32) -> u32 {
        self.ipc_inline_context.swap(context as usize, Relaxed) as u32
    }

    /// Waits until the kernel has ended the thread. Returns false when the time is up.
    pub(super) fn wait_for_exit(&self, timeout: Option<ams_util::TimeSpan>) -> bool {
        let timeout = timeout.map_or(WAIT_INFINITE, |timeout| timeout.as_nanos());
        loop {
            match wait_synchronization_single(self.handle(), timeout) {
                Ok(()) => return true,
                Err(svc::TIMED_OUT) => return false,
                Err(svc::CANCELLED) => {}
                Err(error) => abort_with(error),
            }
        }
    }

    /// Makes this the record of the current thread.
    pub(super) fn enter(&'static self) {
        #[cfg(target_os = "horizon")]
        set_current(self);
        #[cfg(not(target_os = "horizon"))]
        CURRENT.set(Some(self));
    }

    /// Registers the thread that runs already.
    pub(super) fn adopt(&'static self, handle: Handle, stack: Stack, priority: i32, name: &str) {
        self.set_up(handle, stack, priority, name);
        self.state.store(State::Started as u8, SeqCst);
        self.enter();
    }
}

impl Waitable for Thread {
    fn access(&self, f: &mut dyn FnMut(&mut WaiterList, bool)) {
        let mut waiters = self.waiters.lock();
        f(&mut waiters, self.state() == State::Terminated);
    }
}

/// The object is signaled when the thread is done.
impl<'a> From<&'a Thread> for MultiWaitHolder<'a> {
    fn from(thread: &'a Thread) -> Self {
        Self::new(Source::Object(thread))
    }
}

impl fmt::Debug for Thread {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Thread")
            .field("name", &self.name())
            .field("state", &self.state())
            .finish_non_exhaustive()
    }
}

#[doc(alias = "ConvertToHorizonPriority")]
pub(super) fn to_kernel_priority(priority: i32) -> i32 {
    priority + PRIORITY_OFFSET
}

#[doc(alias = "ConvertToUserPriority")]
fn from_kernel_priority(priority: i32) -> i32 {
    priority - PRIORITY_OFFSET
}

/// A copy of the name of a thread. It dereferences to a string.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ThreadName([u8; NAME_SIZE]);

impl core::ops::Deref for ThreadName {
    type Target = str;

    fn deref(&self) -> &str {
        let end = self.0.iter().position(|&byte| byte == 0);
        let bytes = &self.0[..end.unwrap_or(NAME_SIZE)];
        // Half of a name can be here if it changed during the copy.
        match core::str::from_utf8(bytes) {
            Ok(name) => name,
            Err(error) => core::str::from_utf8(&bytes[..error.valid_up_to()]).unwrap_or(""),
        }
    }
}

impl fmt::Debug for ThreadName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        (**self).fmt(f)
    }
}

impl fmt::Display for ThreadName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        (**self).fmt(f)
    }
}

#[cfg(target_os = "horizon")]
mod horizon {
    use super::*;
    use crate::thread::DEFAULT_PRIORITY;
    use ams_svc_user::thread_id;
    use nx_sys::tls::{THREAD_VARS_MAGIC, ThreadVars, set_thread_vars, thread_vars};

    #[allow(unsafe_code)]
    pub fn current() -> &'static Thread {
        let vars = thread_vars();
        assert!(
            vars.magic == THREAD_VARS_MAGIC && !vars.reent.is_null(),
            "the thread is not registered"
        );
        // SAFETY: `set_current` is the only code that sets the pointer. It points to a record that
        // lives forever.
        unsafe { &*vars.reent.cast() }
    }

    #[allow(unsafe_code)]
    pub fn set_current(thread: &'static Thread) {
        let vars = ThreadVars {
            magic: THREAD_VARS_MAGIC,
            handle: thread.handle().0,
            thread: ptr::from_ref(thread)
                .cast_mut()
                .cast::<()>()
                .wrapping_byte_add(offset_of!(Thread, runtime)),
            // This belongs to the C library, which programs do not have. `nx_sys` never sets it, so
            // it tells its threads, which have another record, from the ones of this crate.
            reent: ptr::from_ref(thread).cast_mut().cast(),
            tls_tp: ptr::null_mut(),
        };
        // SAFETY: The record has the handle of this thread, and `current` expects this pointer.
        unsafe { set_thread_vars(vars) };
    }

    static MAIN_THREAD: Thread = Thread::new();

    /// Registers the main thread. The startup code calls this before it uses any lock.
    ///
    /// # Safety
    ///
    /// Only the main thread may call this, with its own handle, and before anything else in this
    /// crate runs.
    #[doc(alias = "ThreadManagerHorizonImpl")]
    #[allow(unsafe_code)]
    pub unsafe fn register_main_thread(handle: Handle, stack_start: usize, stack_size: usize) {
        let stack = Stack {
            original: stack_start,
            start: stack_start,
            size: stack_size,
        };
        MAIN_THREAD.adopt(handle, stack, DEFAULT_PRIORITY, "MainThread");
        let priority = expect_success(thread_priority(handle));
        MAIN_THREAD
            .base_priority
            .store(from_kernel_priority(priority) as i16, Relaxed);
        MAIN_THREAD.set_id(expect_success(thread_id(handle)));
    }
}

#[cfg(target_os = "horizon")]
pub(super) use horizon::current;
#[cfg(target_os = "horizon")]
pub use horizon::register_main_thread;
#[cfg(target_os = "horizon")]
use horizon::set_current;

#[cfg(not(target_os = "horizon"))]
std::thread_local! {
    static CURRENT: core::cell::Cell<Option<&'static Thread>> = const { core::cell::Cell::new(None) };
}

/// Returns the record of the current thread. A thread of the host gets a new one when it does not
/// have one for the current simulation.
#[cfg(not(target_os = "horizon"))]
pub(super) fn current() -> &'static Thread {
    use crate::thread::DEFAULT_PRIORITY;

    let handle = ams_svc_user::current_thread_handle();
    CURRENT
        .get()
        .filter(|thread| thread.handle() == handle)
        .unwrap_or_else(|| {
            let thread = std::boxed::Box::leak(std::boxed::Box::new(Thread::new()));
            thread.adopt(handle, Stack::default(), DEFAULT_PRIORITY, "MainThread");
            thread
        })
}
