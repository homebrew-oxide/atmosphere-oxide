// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Waiting for several objects at once.
//!
//! A [`MultiWaitHolder`] borrows an object and says that a thread wants to wait for it. A call to
//! [`wait_any`] takes a slice of holders and returns the index of the first one with a signaled
//! object. It never clears the signal, so call `try_wait` or the like afterwards.
//!
//! Objects of the kernel and objects of this crate work together: The thread waits in the kernel
//! for the handles, and an object of this crate ends that wait. For this it keeps a list of the
//! holders that wait for it. The lists link holders without allocation, although objects and holders
//! live for different times. This is sound because:
//!
//! - A holder borrows its object, so the object outlives the holder.
//! - A holder is only linked during the call, which borrows it exclusively. So it cannot move, go
//!   away or be part of a second call. A guard unlinks all holders before the call returns or
//!   unwinds. Outside of a call no object knows any holder, and dropping or forgetting one is fine.
//! - The lock of an object protects its list and the links in it. Once a holder is unlinked, no
//!   other thread can reach it or the state of the call.

use core::fmt;
use core::ops::{Deref, DerefMut};

use ams_results::{Result, svc};
use ams_svc::{Handle, WAIT_INFINITE};
use ams_svc_user::{MAX_WAIT_OBJECTS, wait_synchronization};
use ams_util::TimeSpan;

use crate::abort_with;
use crate::queue::QueueEnd;
use crate::tick::uptime;
use crate::waiters::{WaitState, Waiter, WaiterList};

const FOREVER: TimeSpan = TimeSpan::from_nanos(i64::MAX);

/// An object of this crate that threads can wait for together with others.
pub(crate) trait Waitable: Sync {
    /// Locks the object and passes its waiters and whether it is signaled.
    fn access(&self, f: &mut dyn FnMut(&mut WaiterList, bool));

    /// Returns when the object signals itself, as the time since the start of the system.
    #[doc(alias = "GetAbsoluteTimeToWakeup")]
    fn wakeup_time(&self) -> TimeSpan {
        FOREVER
    }
}

/// A queue, which has two states to wait for.
pub(crate) trait WaitableQueue: Sync {
    fn access(&self, end: QueueEnd, f: &mut dyn FnMut(&mut WaiterList, bool));
}

#[derive(Clone, Copy)]
pub(crate) enum Source<'a> {
    None,
    Handle(Handle),
    Object(&'a dyn Waitable),
    Queue(&'a dyn WaitableQueue, QueueEnd),
}

/// A part of a wait for several objects. It borrows the object.
///
/// Create it from a reference to an event, a semaphore, a thread, or an end of a message queue.
#[doc(alias = "MultiWaitHolderType")]
#[doc(alias = "InitializeMultiWaitHolder")]
pub struct MultiWaitHolder<'a> {
    source: Source<'a>,
    user_data: usize,
    waiter: Waiter,
}

// SAFETY: Nothing refers to the waiter outside of a call, and the objects can be shared.
unsafe impl Send for MultiWaitHolder<'_> {}

impl<'a> MultiWaitHolder<'a> {
    pub(crate) const fn new(source: Source<'a>) -> Self {
        Self {
            source,
            user_data: 0,
            waiter: Waiter::new(),
        }
    }

    /// Waits for an object of the kernel. Waiting panics if the handle is not open then.
    pub const fn for_handle(handle: Handle) -> Self {
        Self::new(Source::Handle(handle))
    }

    /// Adds a value that helps to recognize the holder.
    #[must_use]
    pub const fn with_user_data(mut self, user_data: usize) -> Self {
        self.user_data = user_data;
        self
    }

    #[doc(alias = "GetMultiWaitHolderUserData")]
    pub const fn user_data(&self) -> usize {
        self.user_data
    }

    #[doc(alias = "SetMultiWaitHolderUserData")]
    pub const fn set_user_data(&mut self, user_data: usize) {
        self.user_data = user_data;
    }

    /// Locks the object if it belongs to this crate.
    fn access(&self, mut f: impl FnMut(&mut WaiterList, bool)) {
        match self.source {
            Source::None | Source::Handle(_) => {}
            Source::Object(object) => object.access(&mut f),
            Source::Queue(queue, end) => queue.access(end, &mut f),
        }
    }

    fn wakeup_time(&self) -> TimeSpan {
        match self.source {
            Source::Object(object) => object.wakeup_time(),
            Source::None | Source::Handle(_) | Source::Queue(..) => FOREVER,
        }
    }
}

impl fmt::Debug for MultiWaitHolder<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MultiWaitHolder")
            .field("user_data", &self.user_data)
            .finish_non_exhaustive()
    }
}

/// Holders in the waiter lists of their objects, for the time of a call.
struct Linked<'h, 'a> {
    holders: &'h [MultiWaitHolder<'a>],
    /// How many holders are linked, from the start.
    count: usize,
}

impl Drop for Linked<'_, '_> {
    #[doc(alias = "RemoveFromEachObjectList")]
    fn drop(&mut self) {
        for holder in &self.holders[..self.count] {
            holder.access(|waiters, _| {
                // SAFETY: The holder was added to the list of this object.
                unsafe { waiters.remove(&holder.waiter) };
            });
        }
    }
}

impl Linked<'_, '_> {
    /// Links the rest of the holders and returns the first one that is signaled already.
    #[doc(alias = "AddToEachObjectListAndCheckObjectState")]
    fn link_all(&mut self, wait: &WaitState) -> Option<usize> {
        let mut signaled = None;
        for (index, holder) in self.holders.iter().enumerate() {
            holder.access(|waiters, is_signaled| {
                // SAFETY: The drop of this guard removes the holder. The guard borrows the holders,
                // and `wait` outlives the guard in `wait_with`.
                unsafe { waiters.add(&holder.waiter, wait, index) };
                if is_signaled {
                    signaled = signaled.or(Some(index));
                }
            });
            self.count = index + 1;
        }
        signaled
    }
}

/// How a wait in the kernel ended.
enum Wake {
    Signaled(usize),
    Cancelled,
    TimedOut,
}

/// What a thread waits for in the kernel.
struct KernelWait<'k, F> {
    /// Waits for the handles, up to the given number of nanoseconds.
    wait: F,
    /// Runs before the call returns an object that was signaled from the start.
    before_early_return: &'k mut dyn FnMut() -> Result<(), ReceiveError>,
}

#[doc(alias = "WaitAnyImpl")]
fn wait_with(
    holders: &mut [MultiWaitHolder<'_>],
    more_handles: &[Handle],
    timeout: Option<TimeSpan>,
    mut kernel: KernelWait<'_, impl FnMut(&[Handle], i64) -> Result<Wake, ReceiveError>>,
) -> Result<Option<usize>, ReceiveError> {
    let state = WaitState::new();
    let mut linked = Linked { holders, count: 0 };
    let first = linked.link_all(&state);
    let holders = linked.holders;
    if let Some(index) = state.signaled().or(first) {
        (kernel.before_early_return)()?;
        return Ok(Some(index));
    }

    let mut handles = [Handle::INVALID; MAX_WAIT_OBJECTS];
    let mut indices = [0; MAX_WAIT_OBJECTS];
    let mut count = 0;
    let own_handles =
        holders
            .iter()
            .enumerate()
            .filter_map(|(index, holder)| match holder.source {
                Source::Handle(handle) => Some((index, handle)),
                _ => None,
            });
    let more_handles = (holders.len()..).zip(more_handles.iter().copied());
    for (index, handle) in own_handles.chain(more_handles) {
        assert!(count < MAX_WAIT_OBJECTS, "too many objects to wait for");
        handles[count] = handle;
        indices[count] = index as u32;
        count += 1;
    }

    let end = timeout.map_or(FOREVER, |timeout| saturating_add(uptime(), timeout));
    loop {
        let next = next_timer(holders, end);
        let nanoseconds = match next {
            None if timeout.is_none() => WAIT_INFINITE,
            None => time_until(end),
            Some((_, time)) => time_until(time),
        };
        match (kernel.wait)(&handles[..count], nanoseconds) {
            Err(mut error) => {
                error.index = error.index.map(|index| indices[index] as usize);
                return Err(error);
            }
            Ok(Wake::Signaled(index)) => return Ok(Some(indices[index] as usize)),
            Ok(Wake::Cancelled) => {
                // It can also be the late end of an older wait.
                if let Some(index) = state.signaled() {
                    return Ok(Some(index));
                }
            }
            Ok(Wake::TimedOut) => match next {
                None => return Ok(None),
                Some((index, _)) => {
                    let mut is_signaled = false;
                    holders[index].access(|_, signaled| is_signaled = signaled);
                    if is_signaled {
                        return Ok(Some(index));
                    }
                }
            },
        }
    }
}

fn saturating_add(a: TimeSpan, b: TimeSpan) -> TimeSpan {
    TimeSpan::from_nanos(a.as_nanos().saturating_add(b.as_nanos()))
}

fn time_until(time: TimeSpan) -> i64 {
    (time.as_nanos().saturating_sub(uptime().as_nanos())).max(0)
}

/// Returns the first timer that signals before `end`.
#[doc(alias = "RecalcMultiWaitTimeout")]
fn next_timer(holders: &[MultiWaitHolder<'_>], end: TimeSpan) -> Option<(usize, TimeSpan)> {
    holders
        .iter()
        .enumerate()
        .map(|(index, holder)| (index, holder.wakeup_time()))
        .filter(|&(_, time)| time < end)
        .min_by_key(|&(_, time)| time)
}

fn wait_for_handles(handles: &[Handle], nanoseconds: i64) -> Result<Wake, ReceiveError> {
    match wait_synchronization(handles, nanoseconds) {
        Ok(index) => Ok(Wake::Signaled(index)),
        Err(svc::TIMED_OUT) => Ok(Wake::TimedOut),
        Err(svc::CANCELLED) => Ok(Wake::Cancelled),
        Err(error) => abort_with(error),
    }
}

fn wait_for_any(
    holders: &mut [MultiWaitHolder<'_>],
    more_handles: &[Handle],
    timeout: Option<TimeSpan>,
) -> Option<usize> {
    assert!(
        !holders.is_empty() || !more_handles.is_empty(),
        "nothing to wait for"
    );
    let kernel = KernelWait {
        wait: wait_for_handles,
        before_early_return: &mut || Ok(()),
    };
    // Waiting for handles does not fail.
    wait_with(holders, more_handles, timeout, kernel)
        .unwrap_or_else(|error| abort_with(error.error))
}

/// Waits until any object is signaled and returns the index of its holder.
///
/// # Panics
///
/// Panics if there is no holder, if more than [`MAX_WAIT_OBJECTS`] holders are for the kernel, or if
/// a handle is not open.
#[doc(alias = "WaitAny")]
pub fn wait_any(holders: &mut [MultiWaitHolder<'_>]) -> usize {
    wait_for_any(holders, &[], None).expect("a wait without end")
}

/// Like [`wait_any`], and also waits for objects of the kernel.
///
/// Their indices follow those of the holders. A list of handles needs much less memory than holders
/// for them.
///
/// # Panics
///
/// See [`wait_any`].
pub fn wait_any_or_handles(holders: &mut [MultiWaitHolder<'_>], handles: &[Handle]) -> usize {
    wait_for_any(holders, handles, None).expect("a wait without end")
}

/// Returns the index of the first holder with a signaled object.
///
/// # Panics
///
/// See [`wait_any`].
#[doc(alias = "TryWaitAny")]
pub fn try_wait_any(holders: &mut [MultiWaitHolder<'_>]) -> Option<usize> {
    wait_for_any(holders, &[], Some(TimeSpan::ZERO))
}

/// Like [`wait_any`], and returns `None` when the time is up.
///
/// # Panics
///
/// See [`wait_any`].
#[doc(alias = "TimedWaitAny")]
pub fn wait_any_timeout(holders: &mut [MultiWaitHolder<'_>], timeout: TimeSpan) -> Option<usize> {
    wait_for_any(holders, &[], Some(timeout))
}

/// Why [`reply_and_receive`] failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReceiveError {
    pub error: ams_results::Error,
    /// The index of the holder with the session that failed. A failed reply has none.
    pub index: Option<usize>,
}

/// Sends the reply in the message buffer to `reply_target`, then waits like [`wait_any`]. If a
/// session has a request, it is in the message buffer afterwards.
///
/// The error is one of these:
/// - [`SESSION_CLOSED_FOR_REPLY`](ams_results::os::SESSION_CLOSED_FOR_REPLY)
/// - [`SESSION_CLOSED_FOR_RECEIVE`](ams_results::os::SESSION_CLOSED_FOR_RECEIVE) with an index
/// - [`RECEIVE_LIST_BROKEN`](ams_results::os::RECEIVE_LIST_BROKEN) with an index
///
/// # Safety
///
/// The message must be valid, and the memory that its descriptors name must stay valid for the
/// access that they grant. Received descriptors are only valid until the reply.
///
/// # Panics
///
/// See [`wait_any`].
#[doc(alias = "SdkReplyAndReceive")]
pub unsafe fn reply_and_receive(
    holders: &mut [MultiWaitHolder<'_>],
    reply_target: Option<Handle>,
) -> Result<usize, ReceiveError> {
    use ams_results::os;

    assert!(!holders.is_empty(), "nothing to wait for");
    // A wait can need several calls, but only the first one replies.
    let target = core::cell::Cell::new(reply_target.unwrap_or(Handle::INVALID));
    let receive = |handles: &[Handle], nanoseconds: i64| {
        let target = target.replace(Handle::INVALID);
        // SAFETY: The caller prepared the message.
        let (result, index) =
            unsafe { ams_svc_user::reply_and_receive(handles, target, nanoseconds) };
        let index = usize::try_from(index).ok();
        let error = match result {
            Ok(()) => return Ok(Wake::Signaled(index.expect("an index of a handle"))),
            Err(svc::TIMED_OUT) => return Ok(Wake::TimedOut),
            Err(svc::CANCELLED) => return Ok(Wake::Cancelled),
            Err(svc::SESSION_CLOSED) if index.is_none() => os::SESSION_CLOSED_FOR_REPLY,
            Err(svc::SESSION_CLOSED) => os::SESSION_CLOSED_FOR_RECEIVE,
            Err(svc::RECEIVE_LIST_BROKEN) => os::RECEIVE_LIST_BROKEN,
            Err(error) => abort_with(error),
        };
        Err(ReceiveError { error, index })
    };
    let kernel = KernelWait {
        wait: receive,
        before_early_return: &mut || {
            if target.get() != Handle::INVALID {
                // The wait for nothing times out after the reply.
                receive(&[], 0)?;
            }
            Ok(())
        },
    };
    wait_with(holders, &[], None, kernel).map(|index| index.expect("a wait without end"))
}

/// A list of up to `N` holders that can change between waits.
///
/// It dereferences to a slice for [`wait_any`] and the other functions.
#[derive(Debug)]
#[doc(alias = "MultiWaitType")]
#[doc(alias = "InitializeMultiWait")]
pub struct MultiWait<'a, const N: usize> {
    holders: [MultiWaitHolder<'a>; N],
    count: usize,
}

impl<'a, const N: usize> MultiWait<'a, N> {
    pub const fn new() -> Self {
        Self {
            holders: [const { MultiWaitHolder::new(Source::None) }; N],
            count: 0,
        }
    }

    /// Adds a holder at the end.
    ///
    /// # Panics
    ///
    /// Panics if there is no room.
    #[doc(alias = "LinkMultiWaitHolder")]
    pub fn link(&mut self, holder: impl Into<MultiWaitHolder<'a>>) {
        assert!(self.count < N, "too many holders");
        self.holders[self.count] = holder.into();
        self.count += 1;
    }

    /// Removes a holder. The ones behind it move up.
    ///
    /// # Panics
    ///
    /// Panics if there is no holder with this index.
    #[doc(alias = "UnlinkMultiWaitHolder")]
    pub fn unlink(&mut self, index: usize) -> MultiWaitHolder<'a> {
        self.holders[index..self.count].rotate_left(1);
        self.count -= 1;
        core::mem::replace(
            &mut self.holders[self.count],
            MultiWaitHolder::new(Source::None),
        )
    }

    /// Removes all holders.
    #[doc(alias = "UnlinkAllMultiWaitHolder")]
    pub fn clear(&mut self) {
        for holder in &mut self.holders[..self.count] {
            *holder = MultiWaitHolder::new(Source::None);
        }
        self.count = 0;
    }

    /// Moves all holders of `other` to the end of this list.
    ///
    /// # Panics
    ///
    /// Panics if there is no room.
    #[doc(alias = "MoveAllMultiWaitHolder")]
    pub fn append<const M: usize>(&mut self, other: &mut MultiWait<'a, M>) {
        for holder in &mut other.holders[..other.count] {
            self.link(core::mem::replace(
                holder,
                MultiWaitHolder::new(Source::None),
            ));
        }
        other.count = 0;
    }
}

impl<const N: usize> Default for MultiWait<'_, N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'a, const N: usize> Deref for MultiWait<'a, N> {
    type Target = [MultiWaitHolder<'a>];

    fn deref(&self) -> &Self::Target {
        &self.holders[..self.count]
    }
}

impl<const N: usize> DerefMut for MultiWait<'_, N> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.holders[..self.count]
    }
}
